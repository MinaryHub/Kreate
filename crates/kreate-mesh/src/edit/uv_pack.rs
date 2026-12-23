//! Smart UV project: cluster by angle, project each cluster, pack the results.
//!
//! The one unwrap here that is not a closed-form projection. It is still not a
//! solver — a real unwrap minimises distortion over a surface and belongs to
//! Phase 7 — but it is the tool that makes a whole object usable in one press,
//! which projection alone cannot: a projection puts every face on one plane,
//! and an object with faces pointing six ways needs six planes.
//!
//! Three steps, and each is separately testable:
//!
//! 1. **Cluster.** Grow regions of faces whose normals stay within an angle of
//!    the region's average. Adjacent faces only, so a cluster is a connected
//!    patch rather than every face that happens to point the same way — two
//!    parallel walls at opposite ends of a building are two islands, and
//!    packing them as one would put a seam through the middle of the texture.
//! 2. **Project.** Each cluster planar, along its own average normal.
//! 3. **Pack.** Fit the islands into the unit square, side by side.
//!
//! # Uniform texel density
//!
//! Every island is scaled by *one* factor, not fitted to its own box. That is
//! the difference between a usable atlas and a decorative one: scaling each
//! island to fill its slot gives a small face the same number of texels as a
//! large one, so the texture is sharp in some places and blurred in others for
//! no reason the artist can see or control.

use glam::{Vec2, Vec3};

use crate::arena::{ArenaIndex, FaceId, LoopId};
use crate::attribute::{AttrType, Domain};
use crate::bmesh::BMesh;

use super::uv_project::{self, Fit, Projection};

/// How near two faces' normals must be to share a cluster, by default.
///
/// Sixty-six degrees, which is what every tool of this kind uses. Loose enough
/// that a curved surface stays in one piece; tight enough that a box comes
/// apart at its edges, which is where an artist would have cut it.
pub const DEFAULT_ANGLE: f32 = 66.0_f32 * std::f32::consts::PI / 180.0;

/// The gap left between islands, as a fraction of the map.
///
/// Not decoration: a texture is filtered, and two islands touching bleed into
/// each other along the join. The default is about one texel at 512 across,
/// which is the smallest size anyone is likely to bake at.
pub const DEFAULT_MARGIN: f32 = 0.002;

/// How many rotations each island is tried at while packing.
///
/// A heuristic, and named as one. Turning an island to minimise its bounding
/// box is what lets a long diagonal strip lie flat instead of reserving a
/// square, and eight steps over a quarter turn is enough to find most of that
/// — a finer search buys very little because the boxes are then packed into
/// shelves anyway.
const ROTATION_STEPS: usize = 8;

/// Groups faces into connected patches whose normals stay within `angle`.
///
/// Compared against the *cluster's running average* rather than against the
/// seed: a cylinder's side should come off as one strip, and each face on it is
/// only a few degrees from its neighbour but ninety from the first one. Against
/// the average, the cluster follows the curve until it turns too far.
///
/// Seeded in ascending face order and returned in that order, so the result is
/// reproducible — the same rule the islands walk follows, and for the same
/// reason.
pub fn cluster_by_angle(mesh: &BMesh, faces: &[FaceId], angle: f32) -> Vec<Vec<FaceId>> {
    let limit = angle.cos();
    let slots = mesh.slot_count(Domain::Face);
    let mut wanted = vec![false; slots];
    for f in faces {
        if let Some(slot) = wanted.get_mut(f.index() as usize) {
            *slot = true;
        }
    }
    let mut taken = vec![false; slots];
    let mut out = Vec::new();

    for seed in faces {
        if taken.get(seed.index() as usize).copied().unwrap_or(true) {
            continue;
        }
        taken[seed.index() as usize] = true;
        let mut cluster = vec![*seed];
        let mut average = mesh.face_normal(*seed).normalize_or_zero();
        let mut frontier = vec![*seed];

        while let Some(f) = frontier.pop() {
            for l in mesh.face_loops(f) {
                let Some(e) = mesh.loop_edge(l) else {
                    continue;
                };
                for other in mesh.edge_loops(e) {
                    let Some(nf) = mesh.loop_face(other) else {
                        continue;
                    };
                    let slot = nf.index() as usize;
                    if !wanted.get(slot).copied().unwrap_or(false)
                        || taken.get(slot).copied().unwrap_or(true)
                    {
                        continue;
                    }
                    let n = mesh.face_normal(nf).normalize_or_zero();
                    if average.dot(n) < limit {
                        continue;
                    }
                    taken[slot] = true;
                    cluster.push(nf);
                    // Weighted by nothing: an average over faces, not over
                    // area. A large flat face and a small one contribute
                    // equally, which keeps a fan of small faces from being
                    // outvoted by the slab next to it.
                    average = (average + n).normalize_or_zero();
                    if average == Vec3::ZERO {
                        average = n;
                    }
                    frontier.push(nf);
                }
            }
        }
        cluster.sort_by_key(|f| f.index());
        out.push(cluster);
    }
    out
}

/// One island being packed.
struct Placed {
    corners: Vec<LoopId>,
    /// The rotation chosen, in radians.
    rotation: f32,
    /// Extent after rotation, before scaling.
    size: Vec2,
    /// Where the island's lower-left corner goes, before scaling.
    at: Vec2,
}

/// Projects each cluster and packs the results into the unit square.
///
/// Returns how many corners were written.
pub fn smart_project(
    mesh: &mut BMesh,
    faces: &[FaceId],
    layer: &str,
    angle: f32,
    margin: f32,
) -> usize {
    // No `is_empty` guard: with nothing selected there are no clusters, the
    // projection loop does nothing, and `pack` returns zero when the layer
    // does not exist. An early return here changed no behaviour, which a
    // falsification sweep proved by deleting it — so it is gone rather than
    // left as a branch no test can reach.
    let clusters = cluster_by_angle(mesh, faces, angle);

    // Each cluster onto its own plane, at world scale. `Fit::None` is the whole
    // point: fitting each cluster to the unit square here would throw away the
    // relative sizes that the single packing scale is about to preserve.
    for cluster in &clusters {
        let normal = cluster
            .iter()
            .map(|f| mesh.face_normal(*f).normalize_or_zero())
            .fold(Vec3::ZERO, |a, b| a + b)
            .normalize_or_zero();
        let normal = if normal == Vec3::ZERO {
            Vec3::Z
        } else {
            normal
        };
        let (right, up) = plane_basis(normal);
        uv_project::project_with(
            mesh,
            cluster,
            Projection::Planar { right, up },
            layer,
            Fit::None,
        );
    }

    let islands: Vec<Vec<LoopId>> = clusters
        .iter()
        .map(|c| {
            let mut corners: Vec<LoopId> = c.iter().flat_map(|f| mesh.face_loops(*f)).collect();
            corners.sort_by_key(|l| l.index());
            corners.dedup_by_key(|l| l.index());
            corners
        })
        .collect();

    pack(mesh, layer, &islands, margin)
}

/// Packs the given islands into the unit square, in place.
///
/// Useful on its own: an artist who has cut and moved islands by hand wants
/// them tidied without losing the cuts.
pub fn pack(mesh: &mut BMesh, layer: &str, islands: &[Vec<LoopId>], margin: f32) -> usize {
    let Some(uvs) = mesh.attributes().get_f32x2(layer) else {
        return 0;
    };
    let uvs = uvs.to_vec();
    let margin = margin.clamp(0.0, 0.2);

    // --- choose each island's rotation and measure it ----------------------
    let mut placed: Vec<Placed> = Vec::new();
    for corners in islands {
        if corners.is_empty() {
            continue;
        }
        let points: Vec<Vec2> = corners
            .iter()
            .filter_map(|l| uvs.get(l.index() as usize).copied())
            .collect();
        if points.is_empty() {
            continue;
        }
        let (rotation, size) = best_rotation(&points);
        placed.push(Placed {
            corners: corners.clone(),
            rotation,
            size,
            at: Vec2::ZERO,
        });
    }
    if placed.is_empty() {
        return 0;
    }

    // --- shelf-pack baseline, tallest first --------------------------------
    let order = {
        let mut idx: Vec<usize> = (0..placed.len()).collect();
        idx.sort_by(|a, b| {
            placed[*b]
                .size
                .y
                .partial_cmp(&placed[*a].size.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                // By index on a tie, so equal islands do not swap between runs.
                .then(a.cmp(b))
        });
        idx
    };

    let total_area: f32 = placed.iter().map(|p| p.size.x * p.size.y).sum();
    let widest = placed.iter().map(|p| p.size.x).fold(0.0, f32::max);
    let strip = total_area.sqrt().max(widest).max(f32::MIN_POSITIVE);
    let pad = margin * strip;

    let mut cursor = Vec2::ZERO;
    let mut shelf_height = 0.0_f32;
    let mut used = Vec2::ZERO;
    for i in &order {
        let size = placed[*i].size;
        if cursor.x > 0.0 && cursor.x + size.x > strip {
            cursor = Vec2::new(0.0, cursor.y + shelf_height);
            shelf_height = 0.0;
        }
        placed[*i].at = cursor;
        cursor.x += size.x + pad;
        shelf_height = shelf_height.max(size.y + pad);
        used.x = used.x.max(cursor.x);
        used.y = used.y.max(cursor.y + size.y + pad);
    }

    const FLOOR: f32 = 1e-9;
    let mut scale = if used.x <= FLOOR || used.y <= FLOOR {
        1.0
    } else {
        (1.0 / used.x).min(1.0 / used.y)
    };

    // --- occupancy-grid polygon tight packing (nests concave/L-shaped islands) --
    if placed.len() >= 2 && used.x > FLOOR && used.y > FLOOR {
        if let Some((occ_placements, occ_used, occ_scale)) =
            pack_occupancy(mesh, &uvs, &placed, margin)
        {
            if occ_scale > scale * 1.005 && occ_scale.is_finite() {
                for (p, (rot, at)) in placed.iter_mut().zip(occ_placements) {
                    p.rotation = rot;
                    p.at = at;
                }
                used = occ_used;
                scale = occ_scale;
            }
        }
    }
    debug_assert!(scale.is_finite(), "packing scale is {scale}");

    // Centred, so a map that does not fill the square is not jammed into one
    // corner.
    let extent = used * scale;
    let origin = (Vec2::ONE - extent) * 0.5;

    // --- write --------------------------------------------------------------
    let Some(values) = mesh.attributes_mut().make_mut_f32x2(layer) else {
        return 0;
    };
    let mut count = 0;
    for p in &placed {
        let points: Vec<Vec2> = p
            .corners
            .iter()
            .filter_map(|l| uvs.get(l.index() as usize).copied())
            .collect();
        if points.is_empty() {
            continue;
        }
        let (sin, cos) = p.rotation.sin_cos();
        let turn = |v: Vec2| Vec2::new(v.x * cos - v.y * sin, v.x * sin + v.y * cos);
        let mut min = Vec2::splat(f32::INFINITY);
        for v in &points {
            min = min.min(turn(*v));
        }
        for l in &p.corners {
            let slot = l.index() as usize;
            let Some(uv) = uvs.get(slot).copied() else {
                continue;
            };
            if slot >= values.len() {
                continue;
            }
            let local = turn(uv) - min;
            values[slot] = origin + (p.at + local) * scale;
            count += 1;
        }
    }
    count
}

/// Bitset occupancy grid dimensions (128 × 128 cells = 2 `u64` words/row).
const OCC_GRID: usize = 128;

#[derive(Clone)]
struct IslandMask {
    w: usize,
    h: usize,
    /// Two `u64` bitmask words per row (supports widths up to 128).
    rows: Vec<[u64; 2]>,
    rotation: f32,
}

fn rotate_pt(v: Vec2, angle: f32) -> Vec2 {
    let (sin, cos) = angle.sin_cos();
    Vec2::new(v.x * cos - v.y * sin, v.x * sin + v.y * cos)
}

/// Rasterizes an island's 2D triangles (at `rotation`, translated to origin)
/// into a dilated bitmask so concave islands nest without overlapping.
fn rasterize_island(
    tris: &[[Vec2; 3]],
    rotation: f32,
    cell: f32,
    dilate: usize,
) -> Option<IslandMask> {
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = Vec2::splat(f32::NEG_INFINITY);
    let mut rtris: Vec<[Vec2; 3]> = Vec::with_capacity(tris.len());
    for tri in tris {
        let rt = [
            rotate_pt(tri[0], rotation),
            rotate_pt(tri[1], rotation),
            rotate_pt(tri[2], rotation),
        ];
        for p in rt {
            min = min.min(p);
            max = max.max(p);
        }
        rtris.push(rt);
    }
    let size = (max - min).max(Vec2::ZERO);
    let raw_w = ((size.x / cell).ceil() as usize).max(1);
    let raw_h = ((size.y / cell).ceil() as usize).max(1);
    let w = raw_w + dilate * 2;
    let h = raw_h + dilate * 2;
    if w > OCC_GRID || h > OCC_GRID {
        return None;
    }
    let mut raw = vec![[0u64; 2]; raw_h];
    let set_bit = |buf: &mut [[u64; 2]], x: usize, y: usize| {
        if x < OCC_GRID && y < buf.len() {
            buf[y][x >> 6] |= 1u64 << (x & 63);
        }
    };
    for tri in &rtris {
        let a = (tri[0] - min) / cell;
        let b = (tri[1] - min) / cell;
        let c = (tri[2] - min) / cell;
        let x0 = a.x.min(b.x).min(c.x).floor().max(0.0) as usize;
        let y0 = a.y.min(b.y).min(c.y).floor().max(0.0) as usize;
        let x1 = (a.x.max(b.x).max(c.x).ceil() as usize).min(raw_w);
        let y1 = (a.y.max(b.y).max(c.y).ceil() as usize).min(raw_h);
        let area2 = (b - a).perp_dot(c - a);
        for y in y0..y1 {
            for x in x0..x1 {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                // Conservative cell-box test: test cell centre + 4 corners so
                // thin strips never slip between grid samples.
                let hit = if area2.abs() > 1e-8 {
                    let s = area2.signum();
                    [
                        p,
                        Vec2::new(x as f32, y as f32),
                        Vec2::new(x as f32 + 1.0, y as f32),
                        Vec2::new(x as f32, y as f32 + 1.0),
                        Vec2::new(x as f32 + 1.0, y as f32 + 1.0),
                    ]
                    .iter()
                    .any(|&q| {
                        let e0 = (b - a).perp_dot(q - a) * s;
                        let e1 = (c - b).perp_dot(q - b) * s;
                        let e2 = (a - c).perp_dot(q - c) * s;
                        e0 >= -1e-4 && e1 >= -1e-4 && e2 >= -1e-4
                    })
                } else {
                    true
                };
                if hit {
                    set_bit(&mut raw, x, y);
                }
            }
        }
    }
    // Dilate mask by `dilate` cells horizontally and vertically so adjacent
    // islands keep at least `margin` clearance.
    let mut rows = vec![[0u64; 2]; h];
    if dilate == 0 {
        rows.copy_from_slice(&raw);
    } else {
        for (ry, row) in raw.iter().enumerate() {
            if row[0] == 0 && row[1] == 0 {
                continue;
            }
            for rx in 0..raw_w {
                if ((row[rx >> 6] >> (rx & 63)) & 1) == 0 {
                    continue;
                }
                let cy = ry + dilate;
                let cx = rx + dilate;
                for dy in cy.saturating_sub(dilate)..=(cy + dilate).min(h - 1) {
                    for dx in cx.saturating_sub(dilate)..=(cx + dilate).min(w - 1) {
                        set_bit(&mut rows, dx, dy);
                    }
                }
            }
        }
    }
    Some(IslandMask {
        w,
        h,
        rows,
        rotation,
    })
}

fn shift_row(row: [u64; 2], shift: usize) -> [u64; 2] {
    if shift == 0 {
        row
    } else if shift < 64 {
        [
            row[0] << shift,
            (row[1] << shift) | (row[0] >> (64 - shift)),
        ]
    } else {
        let s = shift - 64;
        [0, row[0] << s]
    }
}

fn fits_at(grid: &[[u64; 2]; OCC_GRID], mask: &IslandMask, ox: usize, oy: usize) -> bool {
    if ox + mask.w > OCC_GRID || oy + mask.h > OCC_GRID {
        return false;
    }
    for (dy, &mrow) in mask.rows.iter().enumerate() {
        let shifted = shift_row(mrow, ox);
        let grow = grid[oy + dy];
        if (grow[0] & shifted[0]) != 0 || (grow[1] & shifted[1]) != 0 {
            return false;
        }
    }
    true
}

fn stamp_at(grid: &mut [[u64; 2]; OCC_GRID], mask: &IslandMask, ox: usize, oy: usize) {
    for (dy, &mrow) in mask.rows.iter().enumerate() {
        let shifted = shift_row(mrow, ox);
        grid[oy + dy][0] |= shifted[0];
        grid[oy + dy][1] |= shifted[1];
    }
}

type OccupancyPackResult = (Vec<(f32, Vec2)>, Vec2, f32);

/// Attempts polygon-accurate occupancy-grid packing across 4 quarter-turn
/// orientations per island. Returns `(Vec<(rotation, at)>, used_extent, scale)`.
fn pack_occupancy(
    mesh: &BMesh,
    uvs: &[Vec2],
    placed: &[Placed],
    margin: f32,
) -> Option<OccupancyPackResult> {
    // Extract each island's 2D triangles from the BMesh faces touching its corners.
    let mut island_tris: Vec<Vec<[Vec2; 3]>> = Vec::with_capacity(placed.len());
    let mut island_areas: Vec<f32> = Vec::with_capacity(placed.len());
    let mut seen_faces: Vec<FaceId> = Vec::new();
    // By slot, for whether a face is in the list yet: looked for in the list
    // itself, one island of a hundred thousand faces takes minutes.
    let mut seen = vec![false; mesh.slot_count(Domain::Face)];
    let mut max_dim = 0.0_f32;
    let mut total_poly_area = 0.0_f32;

    for p in placed {
        for f in seen_faces.drain(..) {
            seen[f.index() as usize] = false;
        }
        for &l in &p.corners {
            if let Some(f) = mesh.loop_face(l) {
                if !std::mem::replace(&mut seen[f.index() as usize], true) {
                    seen_faces.push(f);
                }
            }
        }
        let mut tris = Vec::new();
        let mut poly_area = 0.0_f32;
        for &f in &seen_faces {
            let loops = mesh.face_loops(f);
            if loops.len() < 3 {
                continue;
            }
            let Some(&u0) = uvs.get(loops[0].index() as usize) else {
                continue;
            };
            for k in 1..(loops.len() - 1) {
                let (Some(&u1), Some(&u2)) = (
                    uvs.get(loops[k].index() as usize),
                    uvs.get(loops[k + 1].index() as usize),
                ) else {
                    continue;
                };
                poly_area += 0.5 * (u1 - u0).perp_dot(u2 - u0).abs();
                tris.push([u0, u1, u2]);
            }
        }
        if tris.is_empty() || poly_area <= 1e-12 {
            return None;
        }
        max_dim = max_dim.max(p.size.x).max(p.size.y);
        total_poly_area += poly_area;
        island_areas.push(poly_area);
        island_tris.push(tris);
    }

    // Sort largest polygon area first (deterministic tie-break by index).
    let mut order: Vec<usize> = (0..placed.len()).collect();
    order.sort_by(|a, b| {
        island_areas[*b]
            .partial_cmp(&island_areas[*a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(b))
    });

    let dilate = if margin > 0.0 {
        ((margin * OCC_GRID as f32 * 0.6).ceil() as usize).clamp(1, 4)
    } else {
        0
    };
    let mut canvas = (total_poly_area / 0.68).sqrt().max(max_dim * 1.05);
    let quarter_turns = [
        0.0_f32,
        std::f32::consts::FRAC_PI_2,
        std::f32::consts::PI,
        3.0 * std::f32::consts::FRAC_PI_2,
    ];

    for _attempt in 0..7 {
        let cell = canvas / (OCC_GRID as f32 - (dilate * 2) as f32).max(16.0);
        let mut grid = [[0u64; 2]; OCC_GRID];
        let mut results = vec![(0.0_f32, Vec2::ZERO); placed.len()];
        let mut used_cells_x = 0usize;
        let mut used_cells_y = 0usize;
        let mut all_fit = true;

        for &idx in &order {
            let base_rot = placed[idx].rotation;
            let mut best: Option<(usize, usize, usize, usize, IslandMask)> = None;

            for &q in &quarter_turns {
                let rot = base_rot + q;
                let Some(mask) = rasterize_island(&island_tris[idx], rot, cell, dilate) else {
                    continue;
                };
                let max_y = OCC_GRID.saturating_sub(mask.h);
                let max_x = OCC_GRID.saturating_sub(mask.w);
                // Search bottom-left-first; stop early on first tight row match.
                let mut found_for_rot = None;
                'scan: for oy in 0..=max_y {
                    let next_h = used_cells_y.max(oy + mask.h);
                    if let Some((best_side, _, _, _, _)) = &best {
                        if next_h > *best_side {
                            break 'scan;
                        }
                    }
                    for ox in 0..=max_x {
                        if fits_at(&grid, &mask, ox, oy) {
                            let next_w = used_cells_x.max(ox + mask.w);
                            let side = next_w.max(next_h);
                            let score = (side, next_w + next_h, oy, ox);
                            found_for_rot = Some((score, ox, oy));
                            break 'scan;
                        }
                    }
                }
                if let Some(((side, sum, oy, ox), px, py)) = found_for_rot {
                    let take = match &best {
                        None => true,
                        Some((bs, bsum, boy, box_, _)) => {
                            (side, sum, oy, ox) < (*bs, *bsum, *boy, *box_)
                        }
                    };
                    if take {
                        best = Some((side, sum, py, px, mask));
                    }
                }
            }

            if let Some((_, _, py, px, mask)) = best {
                stamp_at(&mut grid, &mask, px, py);
                used_cells_x = used_cells_x.max(px + mask.w);
                used_cells_y = used_cells_y.max(py + mask.h);
                let at = Vec2::new((px + dilate) as f32 * cell, (py + dilate) as f32 * cell);
                results[idx] = (mask.rotation, at);
            } else {
                all_fit = false;
                break;
            }
        }

        if all_fit {
            let mut max_ext = Vec2::ZERO;
            let mut min_ext = Vec2::splat(f32::INFINITY);
            for (idx, (rot, at)) in results.iter().enumerate() {
                let sz = extent_at(
                    &placed[idx]
                        .corners
                        .iter()
                        .filter_map(|l| uvs.get(l.index() as usize).copied())
                        .collect::<Vec<_>>(),
                    *rot,
                );
                min_ext = min_ext.min(*at);
                max_ext = max_ext.max(*at + sz);
            }
            let pad_world = if margin > 0.0 {
                margin * (max_ext.x - min_ext.x).max(max_ext.y - min_ext.y)
            } else {
                0.0
            };
            for (_, at) in &mut results {
                *at -= min_ext;
            }
            let used = (max_ext - min_ext) + Vec2::splat(pad_world);
            if used.x > 1e-9 && used.y > 1e-9 {
                let scale = (1.0 / used.x).min(1.0 / used.y);
                return Some((results, used, scale));
            }
        }
        canvas *= 1.18;
    }
    None
}

/// Computes per-face normalized UV stretch (`0.0` = undistorted, `1.0` = highly
/// stretched or collapsed) by comparing each face's share of total 3D surface
/// area against its share of total UV area.
pub fn face_stretch(mesh: &crate::MeshData, layer: &str) -> Vec<f32> {
    let n_faces = mesh.num_faces() as usize;
    if n_faces == 0 {
        return Vec::new();
    }
    let Some(uvs) = mesh.attributes().get_f32x2(layer) else {
        return vec![0.0; n_faces];
    };
    let positions = mesh.positions();
    let mut a3d = vec![0.0_f32; n_faces];
    let mut auv = vec![0.0_f32; n_faces];
    let mut total_3d = 0.0_f32;
    let mut total_uv = 0.0_f32;
    for (fi, w) in mesh.face_offsets().windows(2).enumerate() {
        let range = w[0] as usize..w[1] as usize;
        let corners = &mesh.corner_verts()[range.clone()];
        let m = corners.len();
        if m < 3 {
            continue;
        }
        let mut n3 = Vec3::ZERO;
        let mut uv_sum = 0.0_f32;
        for i in 0..m {
            let j = (i + 1) % m;
            let p0 = positions
                .get(corners[i] as usize)
                .copied()
                .unwrap_or(Vec3::ZERO);
            let p1 = positions
                .get(corners[j] as usize)
                .copied()
                .unwrap_or(Vec3::ZERO);
            n3 += p0.cross(p1);
            let c0 = range.start + i;
            let c1 = range.start + j;
            let u0 = uvs.get(c0).copied().unwrap_or(Vec2::ZERO);
            let u1 = uvs.get(c1).copied().unwrap_or(Vec2::ZERO);
            uv_sum += u0.x * u1.y - u1.x * u0.y;
        }
        let area3 = n3.length() * 0.5;
        let areauv = (uv_sum * 0.5).abs();
        a3d[fi] = area3;
        auv[fi] = areauv;
        total_3d += area3;
        total_uv += areauv;
    }
    if total_3d <= 1e-12 || total_uv <= 1e-12 {
        return vec![0.0; n_faces];
    }
    let mut out = vec![0.0_f32; n_faces];
    for fi in 0..n_faces {
        let r3 = a3d[fi] / total_3d;
        let ru = auv[fi] / total_uv;
        if r3 <= 1e-12 && ru <= 1e-12 {
            out[fi] = 0.0;
        } else if r3 <= 1e-12 || ru <= 1e-12 {
            out[fi] = 1.0;
        } else {
            let ratio = (ru / r3).max(r3 / ru);
            // Smooth 0..1 distortion score: 1.0 ratio -> 0.0, 4.0+ ratio -> ~1.0.
            out[fi] = (1.0 - (1.0 / ratio)).clamp(0.0, 1.0);
        }
    }
    out
}

/// The rotation, in `0..pi/2`, whose bounding box has the least area.
///
/// A quarter turn is enough: past it the box repeats, only transposed.
fn best_rotation(points: &[Vec2]) -> (f32, Vec2) {
    let mut best = (0.0_f32, extent_at(points, 0.0));
    let mut best_area = best.1.x * best.1.y;
    for step in 1..ROTATION_STEPS {
        let angle = step as f32 * std::f32::consts::FRAC_PI_2 / ROTATION_STEPS as f32;
        let size = extent_at(points, angle);
        let area = size.x * size.y;
        if area < best_area {
            best = (angle, size);
            best_area = area;
        }
    }
    best
}

fn extent_at(points: &[Vec2], angle: f32) -> Vec2 {
    let (sin, cos) = angle.sin_cos();
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = Vec2::splat(f32::NEG_INFINITY);
    for v in points {
        let t = Vec2::new(v.x * cos - v.y * sin, v.x * sin + v.y * cos);
        min = min.min(t);
        max = max.max(t);
    }
    (max - min).max(Vec2::ZERO)
}

/// Two axes spanning the plane perpendicular to `normal`.
///
/// The reference is chosen away from the normal, because a cross product with
/// a nearly parallel vector loses all its precision — and a normal of exactly
/// `Z` is the common case, not the exception.
fn plane_basis(normal: Vec3) -> (Vec3, Vec3) {
    let reference = if normal.z.abs() < 0.9 {
        Vec3::Z
    } else {
        Vec3::X
    };
    let right = reference.cross(normal).normalize_or_zero();
    let right = if right == Vec3::ZERO { Vec3::X } else { right };
    let up = normal.cross(right);
    (right, up)
}

/// Ensures the layer exists, so a smart project can be the first thing that
/// ever touched this mesh's UVs.
pub fn ensure_layer(mesh: &mut BMesh, layer: &str) {
    let len = mesh.slot_count(Domain::Corner);
    mesh.attributes_mut()
        .ensure(layer, Domain::Corner, AttrType::F32x2, len);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    const LAYER: &str = uv_project::DEFAULT_LAYER;

    fn bmesh(mesh: &crate::MeshData) -> BMesh {
        BMesh::from_mesh_data(mesh)
    }

    fn all_faces(bm: &BMesh) -> Vec<FaceId> {
        bm.face_ids().collect()
    }

    fn uvs(bm: &BMesh) -> Vec<Vec2> {
        bm.attributes().get_f32x2(LAYER).unwrap().to_vec()
    }

    /// The axis-aligned box of one island's UVs.
    fn island_box(bm: &BMesh, faces: &[FaceId]) -> (Vec2, Vec2) {
        let uvs = uvs(bm);
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        for f in faces {
            for l in bm.face_loops(*f) {
                let uv = uvs[l.index() as usize];
                min = min.min(uv);
                max = max.max(uv);
            }
        }
        (min, max)
    }

    /// The area of a face in world space.
    ///
    /// Newell's method rather than a triangle's cross product: an n-gon here
    /// is routinely a little non-planar, and the test compares against it.
    fn face_area(mesh: &BMesh, f: FaceId) -> f32 {
        let verts = mesh.face_verts(f);
        if verts.len() < 3 {
            return 0.0;
        }
        let mut normal = Vec3::ZERO;
        for i in 0..verts.len() {
            let a = mesh.position(verts[i]).unwrap_or(Vec3::ZERO);
            let b = mesh
                .position(verts[(i + 1) % verts.len()])
                .unwrap_or(Vec3::ZERO);
            normal += a.cross(b);
        }
        normal.length() * 0.5
    }

    /// Twice the signed area of a face in UV space.
    fn uv_area(bm: &BMesh, f: FaceId) -> f32 {
        let uvs = uvs(bm);
        let ring: Vec<Vec2> = bm
            .face_loops(f)
            .iter()
            .map(|l| uvs[l.index() as usize])
            .collect();
        let mut sum = 0.0;
        for i in 0..ring.len() {
            let a = ring[i];
            let b = ring[(i + 1) % ring.len()];
            sum += a.x * b.y - b.x * a.y;
        }
        (sum * 0.5).abs()
    }

    #[test]
    fn a_cube_clusters_into_six() {
        // Adjacent faces are ninety degrees apart, which is past any sensible
        // limit, so a box comes apart at its edges — where an artist would
        // have cut it.
        let mut bm = bmesh(&primitives::cube(2.0));
        let faces = all_faces(&bm);
        let clusters = cluster_by_angle(&bm, &faces, DEFAULT_ANGLE);
        assert_eq!(
            clusters.len(),
            6,
            "{:?}",
            clusters.iter().map(Vec::len).collect::<Vec<_>>()
        );
        let _ = &mut bm;
    }

    #[test]
    fn a_flat_grid_clusters_into_one() {
        let bm = bmesh(&primitives::grid(2.0, 4, 4));
        let faces = all_faces(&bm);
        let clusters = cluster_by_angle(&bm, &faces, DEFAULT_ANGLE);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].len(), faces.len());
    }

    #[test]
    fn a_cylinder_side_stays_one_cluster_and_the_caps_come_off() {
        // The case that decides whether the average is tracked or the seed is.
        // Each side face is a few degrees from its neighbour and ninety from
        // the first one: against the seed the strip would break into pieces
        // the artist would then have to sew back together.
        let bm = bmesh(&primitives::cylinder(1.0, 2.0, 24));
        let faces = all_faces(&bm);
        let clusters = cluster_by_angle(&bm, &faces, DEFAULT_ANGLE);

        let sides: Vec<&Vec<FaceId>> = clusters.iter().filter(|c| c.len() > 2).collect();
        assert_eq!(
            sides.len(),
            1,
            "the side came off as {} pieces: {:?}",
            sides.len(),
            clusters.iter().map(Vec::len).collect::<Vec<_>>()
        );
        assert_eq!(sides[0].len(), 24, "the side is not whole");
        // And the two caps are their own clusters, because they face along the
        // axis rather than across it.
        assert_eq!(clusters.len(), 3);
    }

    #[test]
    fn the_angle_limit_is_what_decides() {
        // Guards the test above: at a limit tight enough, even the cylinder's
        // side has to come apart. Without this, a clustering that ignored the
        // angle entirely and returned one cluster per connected component
        // would pass every other test here.
        let bm = bmesh(&primitives::cylinder(1.0, 2.0, 24));
        let faces = all_faces(&bm);
        let tight = cluster_by_angle(&bm, &faces, 5.0_f32.to_radians());
        assert!(
            tight.len() > 3,
            "a five-degree limit still gave {} clusters",
            tight.len()
        );
        // And at a limit loose enough, everything joins.
        let loose = cluster_by_angle(&bm, &faces, 179.0_f32.to_radians());
        assert_eq!(loose.len(), 1, "a 179-degree limit gave {}", loose.len());
    }

    #[test]
    fn every_island_lands_inside_the_unit_square() {
        let mut bm = bmesh(&primitives::cube(2.0));
        let faces = all_faces(&bm);
        let n = smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, DEFAULT_MARGIN);
        assert_eq!(n, 24);

        for uv in uvs(&bm) {
            assert!(
                uv.x >= -1e-4 && uv.x <= 1.0 + 1e-4 && uv.y >= -1e-4 && uv.y <= 1.0 + 1e-4,
                "a corner landed outside the map at {uv:?}"
            );
        }
    }

    #[test]
    fn islands_do_not_overlap() {
        // Checked as disjoint bounding boxes, which is what a shelf packer
        // guarantees and therefore what is honest to assert. Two overlapping
        // islands share texels, and painting one paints the other.
        let mut bm = bmesh(&primitives::cube(2.0));
        let faces = all_faces(&bm);
        let clusters = cluster_by_angle(&bm, &faces, DEFAULT_ANGLE);
        smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, DEFAULT_MARGIN);

        let boxes: Vec<(Vec2, Vec2)> = clusters.iter().map(|c| island_box(&bm, c)).collect();
        for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                let (amin, amax) = boxes[i];
                let (bmin, bmax) = boxes[j];
                let apart = amax.x <= bmin.x + 1e-4
                    || bmax.x <= amin.x + 1e-4
                    || amax.y <= bmin.y + 1e-4
                    || bmax.y <= amin.y + 1e-4;
                assert!(
                    apart,
                    "islands {i} and {j} overlap: {amin:?}..{amax:?} vs {bmin:?}..{bmax:?}"
                );
            }
        }
    }

    #[test]
    fn texel_density_is_uniform_across_the_islands() {
        // The claim that makes the atlas usable rather than decorative. Two
        // faces of the same area in 3D must have the same area in UV space,
        // whichever island they ended up on — otherwise the texture is sharp
        // in places and blurred in others for no reason the artist can see.
        //
        // A cube's six faces are all the same size, so their UV areas must be
        // too. Fitting each island to its own slot would also pass on a cube's
        // *equal* islands, which is why the next test uses unequal ones.
        let mut bm = bmesh(&primitives::cube(2.0));
        let faces = all_faces(&bm);
        smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, DEFAULT_MARGIN);

        let areas: Vec<f32> = faces.iter().map(|f| uv_area(&bm, *f)).collect();
        let first = areas[0];
        assert!(first > 1e-5, "the faces collapsed: {areas:?}");
        for a in &areas {
            assert!(
                (a - first).abs() < first * 0.02,
                "a cube's faces got different texel densities: {areas:?}"
            );
        }
    }

    /// A slab: six faces, three different areas, six separate clusters.
    ///
    /// A cube cannot tell a uniform scale from a per-island fit, because its
    /// six islands are the same size either way — which is exactly how two
    /// falsification breaks survived the first version of these tests.
    fn slab() -> BMesh {
        let mut mesh = primitives::cube(2.0);
        {
            let positions = mesh.positions_mut();
            for p in positions.iter_mut() {
                p.y *= 0.25;
                p.z *= 2.5;
            }
        }
        bmesh(&mesh)
    }

    #[test]
    fn unequal_islands_keep_their_relative_sizes() {
        // The claim a per-island fit gets wrong, and the reason the whole
        // packer uses one scale: a face four times the area in 3D must be four
        // times the area on the map, whichever island it landed on. Fitting
        // each island to its own slot gives a small face as many texels as a
        // large one, so the texture is sharp in places and blurred in others
        // for no reason the artist can see.
        let mut bm = slab();
        let faces = all_faces(&bm);
        let clusters = cluster_by_angle(&bm, &faces, DEFAULT_ANGLE);
        assert_eq!(clusters.len(), 6, "the slab is not six islands");

        // The premise: the islands genuinely differ in size, so the assertion
        // below can fail.
        let world: Vec<f32> = faces.iter().map(|f| face_area(&bm, *f)).collect();
        let largest = world.iter().copied().fold(0.0, f32::max);
        let smallest = world.iter().copied().fold(f32::INFINITY, f32::min);
        assert!(
            largest / smallest > 3.0,
            "the slab's faces are too alike to tell the two scalings apart: \
             {smallest} to {largest}"
        );

        smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, DEFAULT_MARGIN);

        let ratios: Vec<f32> = faces
            .iter()
            .map(|f| uv_area(&bm, *f) / face_area(&bm, *f))
            .collect();
        let first = ratios[0];
        assert!(first > 1e-9, "the faces collapsed: {ratios:?}");
        for r in &ratios {
            assert!(
                (r - first).abs() < first * 0.05,
                "texel density is not uniform across unequal islands: {ratios:?}"
            );
        }
    }

    #[test]
    fn the_atlas_is_not_mostly_wasted() {
        // A regression guard, and deliberately only that. It is *not* a
        // measure of packing quality: reversing the shelf order leaves these
        // numbers unchanged, so this cannot tell a good order from a bad one
        // — see the comment on the sort.
        //
        // What it catches is the packer becoming much worse than it is: a
        // scale computed from the wrong extent, a pad applied per island
        // instead of once, an island placed outside the strip.
        //
        // The floors are what the packer measures at today, less a margin.
        // Named per shape because they differ for a real reason: a cylinder's
        // side is one very wide island, and a shelf as wide as the widest
        // member leaves the rest of that shelf empty. That is a limitation of
        // shelf packing rather than a defect, and hiding it behind a single
        // loose bound would misrepresent it.
        for (name, mut bm, floor) in [
            ("cube", bmesh(&primitives::cube(2.0)), 0.60),
            ("slab", slab(), 0.50),
            // One wide island and two small ones: a third of the map, and
            // that is the shape of the answer, not a bug.
            ("cylinder", bmesh(&primitives::cylinder(1.0, 2.0, 16)), 0.30),
            ("sphere", bmesh(&primitives::uv_sphere(1.0, 16, 8)), 0.90),
        ] {
            let faces = all_faces(&bm);
            let clusters = cluster_by_angle(&bm, &faces, DEFAULT_ANGLE);
            smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, 0.0);
            let used: f32 = clusters
                .iter()
                .map(|c| {
                    let (min, max) = island_box(&bm, c);
                    let size = max - min;
                    size.x * size.y
                })
                .sum();
            assert!(
                used > floor,
                "{name}: the islands fill {:.0}% of the map, against a floor of \
                 {:.0}%",
                used * 100.0,
                floor * 100.0
            );
        }
    }

    #[test]
    fn a_large_face_gets_more_of_the_map_than_a_small_one() {
        // The other half of uniform density, and the half a per-island fit
        // gets wrong: the *ratio* between islands has to survive packing. Two
        // planes, one four times the area of the other, in one selection.
        // A 2x2 grid with one quadrant stretched, so its four faces have
        // genuinely different areas.
        let mut mesh = primitives::grid(2.0, 2, 2);
        {
            let positions = mesh.positions_mut();
            for p in positions.iter_mut() {
                if p.x > 0.0 {
                    p.x *= 3.0;
                }
                if p.y > 0.0 {
                    p.y *= 3.0;
                }
            }
        }
        let mut bm = bmesh(&mesh);
        let faces = all_faces(&bm);
        smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, DEFAULT_MARGIN);

        // Every face is on the same island here, so this is really a check
        // that the projection kept relative sizes — but that is exactly the
        // property `Fit::None` inside `smart_project` is there for, and
        // switching it to `Fit::Bounds` breaks it.
        let mut ratios: Vec<f32> = Vec::new();
        for f in &faces {
            let world = face_area(&bm, *f);
            let uv = uv_area(&bm, *f);
            assert!(world > 1e-6 && uv > 1e-9, "{world} {uv}");
            ratios.push(uv / world);
        }
        let first = ratios[0];
        for r in &ratios {
            assert!(
                (r - first).abs() < first * 0.02,
                "UV area is not proportional to world area: {ratios:?}"
            );
        }
    }

    #[test]
    fn the_margin_separates_the_islands_and_not_only_the_edge() {
        // The gap between islands is what a margin is *for*: a texture is
        // filtered, and two islands touching bleed into each other along the
        // join. The first version of this test only looked at the outer edge,
        // and the first version of the packer only inset the outer square — so
        // adjacent islands touched exactly, their shared corners coincided,
        // and the island walk merged them back together.
        let mut bm = bmesh(&primitives::cube(2.0));
        let faces = all_faces(&bm);
        let margin = 0.02;
        let clusters = cluster_by_angle(&bm, &faces, DEFAULT_ANGLE);
        smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, margin);

        for uv in uvs(&bm) {
            assert!(
                uv.x > margin * 0.3 && uv.x < 1.0 - margin * 0.3,
                "a corner sat on the edge at {uv:?}"
            );
        }

        // And between: the closest pair of island boxes is at least most of a
        // margin apart on the axis that separates them.
        let boxes: Vec<(Vec2, Vec2)> = clusters.iter().map(|c| island_box(&bm, c)).collect();
        let mut closest = f32::INFINITY;
        for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                let (amin, amax) = boxes[i];
                let (bmin, bmax) = boxes[j];
                // Distance between the boxes, zero if they touch or overlap.
                let dx = (bmin.x - amax.x).max(amin.x - bmax.x);
                let dy = (bmin.y - amax.y).max(amin.y - bmax.y);
                closest = closest.min(dx.max(dy));
            }
        }
        assert!(
            closest > margin * 0.3,
            "the closest islands are {closest} apart, against a margin of {margin}"
        );

        // Which is what keeps them separate islands at all.
        assert_eq!(
            super::super::uv_edit::islands(&bm, LAYER).len(),
            6,
            "packing merged islands back together"
        );
    }

    #[test]
    fn packing_twice_gives_the_same_layout() {
        // An artist who repacks must get the same answer. A shelf order that
        // depended on iteration accident would move the whole atlas every
        // time, invalidating any texture already painted against it.
        let run = || {
            let mut bm = bmesh(&primitives::cylinder(1.0, 2.0, 12));
            let faces = all_faces(&bm);
            smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, DEFAULT_MARGIN);
            uvs(&bm)
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn rotating_an_island_is_tried_and_helps() {
        // A long diagonal strip reserves a square box unrotated. Checked as a
        // property of `best_rotation` rather than through the packer, so the
        // claim is about the mechanism and not about a layout.
        let diagonal: Vec<Vec2> = (0..10)
            .map(|i| Vec2::new(i as f32 * 0.1, i as f32 * 0.1))
            .collect();
        let (angle, size) = best_rotation(&diagonal);
        assert!(angle > 0.0, "no rotation was chosen for a diagonal strip");
        let unrotated = extent_at(&diagonal, 0.0);
        assert!(
            size.x * size.y < unrotated.x * unrotated.y,
            "the chosen rotation is not smaller: {size:?} vs {unrotated:?}"
        );
    }

    #[test]
    fn an_empty_selection_writes_nothing() {
        // The claim is that the layer is *created* by the work, so the fixture
        // has to start without one — and a primitive now arrives with its own.
        let mut mesh = primitives::cube(2.0);
        mesh.attributes_mut().remove(LAYER);
        let mut bm = bmesh(&mesh);
        assert_eq!(
            smart_project(&mut bm, &[], LAYER, DEFAULT_ANGLE, DEFAULT_MARGIN),
            0
        );
        assert!(bm.attributes().get(LAYER).is_none());
    }

    #[test]
    fn a_degenerate_island_does_not_produce_a_nan() {
        // A cluster seen exactly edge-on projects to a line, and one of zero
        // extent to a point. Dividing by that extent would put NaN in the
        // layer, which reaches the GPU as a hole in the mesh.
        let mut bm = bmesh(&primitives::grid(2.0, 2, 2));
        let faces = all_faces(&bm);
        ensure_layer(&mut bm, LAYER);
        if let Some(v) = bm.attributes_mut().make_mut_f32x2(LAYER) {
            for uv in v.iter_mut() {
                *uv = Vec2::splat(0.25);
            }
        }
        let islands: Vec<Vec<LoopId>> =
            vec![faces.iter().flat_map(|f| bm.face_loops(*f)).collect()];
        pack(&mut bm, LAYER, &islands, DEFAULT_MARGIN);
        for uv in uvs(&bm) {
            assert!(uv.is_finite(), "{uv:?}");
        }
    }

    #[test]
    fn packing_an_existing_layout_keeps_the_cuts() {
        // `pack` on its own is for an artist who has cut and arranged islands
        // by hand and wants them tidied. It must not merge them: the corners
        // of each island stay together.
        let mut bm = bmesh(&primitives::cube(2.0));
        let faces = all_faces(&bm);
        uv_project::project(&mut bm, &faces, Projection::Box, LAYER);
        let clusters = cluster_by_angle(&bm, &faces, DEFAULT_ANGLE);
        let islands: Vec<Vec<LoopId>> = clusters
            .iter()
            .map(|c| c.iter().flat_map(|f| bm.face_loops(*f)).collect())
            .collect();

        assert_eq!(pack(&mut bm, LAYER, &islands, DEFAULT_MARGIN), 24);
        let boxes: Vec<(Vec2, Vec2)> = clusters.iter().map(|c| island_box(&bm, c)).collect();
        // Six islands, six boxes, none of them the whole map.
        for (min, max) in &boxes {
            assert!(
                (max.x - min.x) < 0.9 && (max.y - min.y) < 0.9,
                "an island spans the map: {min:?}..{max:?}"
            );
        }
    }

    #[test]
    fn concave_l_shaped_islands_nest_tighter_than_shelf_aabbs() {
        // Two identical L-shaped islands (each made of 3 unit squares = area 3,
        // bounding box 2x2 = area 4). Shelf AABB packing puts them side by side
        // (4x2 -> scale 0.25 -> total UV area 6 * 0.0625 = 0.375).
        // Occupancy tight packing rotates one 180° and nests them into ~2x3!
        let make_l = |bm: &mut BMesh, ox: f32| -> Vec<LoopId> {
            let quad = |bm: &mut BMesh, x0: f32, y0: f32| -> FaceId {
                let v0 = bm.add_vert(Vec3::new(ox + x0, y0, 0.0));
                let v1 = bm.add_vert(Vec3::new(ox + x0 + 1.0, y0, 0.0));
                let v2 = bm.add_vert(Vec3::new(ox + x0 + 1.0, y0 + 1.0, 0.0));
                let v3 = bm.add_vert(Vec3::new(ox + x0, y0 + 1.0, 0.0));
                bm.add_face(&[v0, v1, v2, v3]).unwrap()
            };
            let f0 = quad(bm, 0.0, 0.0);
            let f1 = quad(bm, 1.0, 0.0);
            let f2 = quad(bm, 0.0, 1.0);
            [f0, f1, f2]
                .into_iter()
                .flat_map(|f| bm.face_loops(f))
                .collect()
        };
        let mut bm = BMesh::new();
        let i0 = make_l(&mut bm, 0.0);
        let i1 = make_l(&mut bm, 5.0);
        ensure_layer(&mut bm, LAYER);
        // Set raw world XY as initial UVs.
        let mut uv_init = vec![Vec2::ZERO; bm.slot_count(Domain::Corner)];
        for f in bm.face_ids() {
            for l in bm.face_loops(f) {
                let v = bm.loop_vert(l).unwrap();
                let p = bm.position(v).unwrap();
                uv_init[l.index() as usize] = Vec2::new(p.x, p.y);
            }
        }
        bm.attributes_mut()
            .make_mut_f32x2(LAYER)
            .unwrap()
            .copy_from_slice(&uv_init);

        let n = pack(&mut bm, LAYER, &[i0, i1], 0.0);
        assert_eq!(n, 24);
        let total_uv_area: f32 = bm.face_ids().map(|f| uv_area(&bm, f)).sum();
        // Shelf AABB gives 6 / 16 = 0.375. Nested occupancy packing beats 0.50!
        assert!(
            total_uv_area > 0.50,
            "expected concave nesting > 50% coverage (shelf=37.5%), got {:.1}%",
            total_uv_area * 100.0
        );
    }

    #[test]
    fn face_stretch_is_zero_for_uniform_cube_and_high_for_squashed_face() {
        let mut bm = bmesh(&primitives::cube(2.0));
        let faces = all_faces(&bm);
        smart_project(&mut bm, &faces, LAYER, DEFAULT_ANGLE, DEFAULT_MARGIN);
        let md = bm.to_mesh_data();
        let uniform = face_stretch(&md, LAYER);
        assert_eq!(uniform.len(), 6);
        assert!(
            uniform.iter().all(|&s| s < 0.05),
            "expected near-zero stretch on smart-projected cube, got {uniform:?}"
        );
        // Squash face 0's UVs by 10x in U and verify stretch spikes on face 0.
        let mut md2 = md.clone();
        let f0_range = md2.face_offsets()[0] as usize..md2.face_offsets()[1] as usize;
        let uv_slice = md2.attributes_mut().make_mut_f32x2(LAYER).unwrap();
        for c in f0_range {
            uv_slice[c].x *= 0.1;
        }
        let stretched = face_stretch(&md2, LAYER);
        assert!(
            stretched[0] > 0.80,
            "expected high stretch on squashed face 0, got {:?}",
            stretched
        );
    }
}
