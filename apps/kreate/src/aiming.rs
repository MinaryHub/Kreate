//! Aiming a lamp by clicking where it is to be seen: the Lights window says
//! what the click means, and the lamp goes to where it does that at the place
//! under the pointer. It follows while the button is held, all of it one step.

use std::sync::Arc;

use kreate::shell::lights::Aim;
use kreate_mesh::MeshData;
use kreate_render::mesh_gpu::DEFAULT_AUTO_SMOOTH;

use super::*;

/// A place on what is under the pointer, seen from `eye`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    at: DVec3,
    facing: DVec3,
    eye: DVec3,
}

/// What is kept from one move of the pointer to the next.
#[derive(Default)]
pub(super) struct Aiming {
    /// The button is down, and whether the lamp was moved since it went down.
    held: Option<bool>,
    /// What is to throw a shadow, once that is clicked.
    casts: Option<Spot>,
    /// What the status line last asked for.
    said: Option<(Aim, bool)>,
    /// How the skin last clicked on is shaded, corner by corner.
    skin: Option<(Arc<MeshData>, Vec<glam::Vec3>)>,
}

/// The way a face is shaded at a place on it: a highlight stands where the
/// shading has it, not where the flat of the face would.
fn shading_at(mesh: &MeshData, corners: &[glam::Vec3], face: u32, at: glam::Vec3) -> glam::Vec3 {
    let ring = mesh.face_verts(face);
    let first = mesh.face_corner_range(face).start;
    let place = |i: usize| mesh.positions()[ring[i] as usize];
    let normal = |i: usize| corners.get(first + i).copied().unwrap_or_default();
    // Of the fan's triangles the one it is in, or is least far out of.
    let mut best = (f32::NEG_INFINITY, glam::Vec3::ZERO);
    for i in 1..ring.len().saturating_sub(1) {
        let (a, b, c) = (place(0), place(i), place(i + 1));
        let across = (b - a).cross(c - a);
        let twice = across.length_squared();
        if twice <= 0.0 {
            continue;
        }
        let v = (at - a).cross(c - a).dot(across) / twice;
        let w = (b - a).cross(at - a).dot(across) / twice;
        let parts = [1.0 - v - w, v, w];
        let inside = parts.into_iter().fold(f32::INFINITY, f32::min);
        if inside > best.0 {
            let [u, v, w] = parts.map(|p| p.max(0.0));
            let n = normal(0) * u + normal(i) * v + normal(i + 1) * w;
            best = (inside, n);
        }
    }
    best.1.normalize_or_zero()
}

impl App {
    /// The place under the pointer; the floor, where there is nothing else.
    fn aimed_at(&mut self) -> Option<Spot> {
        let (eye, way) = self.cursor_ray()?;
        let hit = (self.pick).raycast(&self.doc, &self.evaluated, eye, way, f64::INFINITY);
        let Some(hit) = hit else {
            let far = -eye.z / way.z;
            return (far.is_finite() && far > 0.0).then(|| Spot {
                at: eye + way * far,
                facing: DVec3::Z,
                eye,
            });
        };
        let (_, mesh) = self.evaluated.iter().find(|(id, _)| *id == hit.object)?;
        let mesh = mesh.clone();
        let known = self.aiming.skin.take();
        let known = known.filter(|(of, _)| Arc::ptr_eq(of, &mesh));
        let (mesh, corners) = known.unwrap_or_else(|| {
            let corners = mesh.resolved_corner_normals(DEFAULT_AUTO_SMOOTH);
            let corners = corners.into_owned();
            (mesh, corners)
        });
        let world = self.doc.world_transform(hit.object);
        let back = world.inverse();
        let here = back.transform_point3(hit.point).as_vec3();
        let normal = shading_at(&mesh, &corners, hit.face, here).as_dvec3();
        self.aiming.skin = Some((mesh, corners));
        Some(Spot {
            at: hit.point,
            facing: (back.matrix3.transpose() * normal).normalize_or(-way),
            eye,
        })
    }

    /// Whether a click in the view aims a lamp.
    pub(super) fn is_aiming(&self) -> bool {
        self.ui.lights.aiming.is_some()
    }

    /// Whether the pointer's moves do.
    pub(super) fn aiming_follows(&self) -> bool {
        self.aiming.held.is_some()
    }

    /// Says what to click, when that is another thing than before.
    pub(super) fn follow_aiming(&mut self) {
        let mode = self.ui.lights.aiming;
        if mode != Some(Aim::Shadow) {
            self.aiming.casts = None;
        }
        let says = mode.map(|m| (m, self.aiming.casts.is_some()));
        if says == self.aiming.said {
            return;
        }
        self.aiming.said = says;
        let key = match says {
            None => "",
            Some((Aim::Reflection, _)) => "lights-aim-reflection-hint",
            Some((Aim::Light, _)) => "lights-aim-light-hint",
            Some((Aim::Rim, _)) => "lights-aim-rim-hint",
            Some((Aim::Shadow, false)) => "lights-aim-shadow-hint",
            Some((Aim::Shadow, true)) => "lights-aim-shadow-where",
        };
        let said = match key {
            "" => String::new(),
            key => self.ui.catalog.get(key),
        };
        self.status(&said);
    }

    pub(super) fn stop_aiming(&mut self) {
        self.ui.lights.aiming = None;
        self.aiming.held = None;
        self.follow_aiming();
        self.redraw.set(RedrawReason::UI);
    }

    /// The left button goes down in the view.
    pub(super) fn aim_press(&mut self) {
        let Some(mode) = self.ui.lights.aiming else {
            return;
        };
        if mode == Aim::Shadow && self.aiming.casts.is_none() {
            self.aiming.casts = self.aimed_at();
            self.follow_aiming();
            return;
        }
        self.aiming.held = Some(false);
        self.aim_here();
    }

    /// And up again.
    pub(super) fn aim_release(&mut self) {
        let moved = self.aiming.held.take() == Some(true);
        // One object's shadow is put, and the next one's may be.
        if moved && self.aiming.casts.take().is_some() {
            self.follow_aiming();
        }
    }

    /// Puts the lamp where it does what is asked at the place under the
    /// pointer.
    pub(super) fn aim_here(&mut self) {
        let (Some(mode), Some(moved)) = (self.ui.lights.aiming, self.aiming.held) else {
            return;
        };
        let Some(spot) = self.aimed_at() else {
            return;
        };
        // What is lit is where the button went down, whatever the pointer is
        // over: for a shadow, the object that throws it.
        let of = match mode {
            Aim::Shadow => self.aiming.casts,
            _ => Some(spot),
        };
        let Some(of) = of else {
            return;
        };
        let mode = Aim::ALL.iter().position(|m| *m == mode).unwrap_or(0);
        let mut p = PropertyMap::new();
        p.set("mode", PropertyValue::Enum(mode as u32));
        p.set("at", PropertyValue::Vec3(of.at.to_array()));
        p.set("normal", PropertyValue::Vec3(of.facing.to_array()));
        p.set("eye", PropertyValue::Vec3(of.eye.to_array()));
        p.set("shadow", PropertyValue::Vec3(spot.at.to_array()));
        if moved {
            self.ui.queue.push(Command::AdjustLast { params: p });
            self.redraw.set(RedrawReason::SCENE_CHANGED);
        } else {
            self.run_op("light.aim", p.clone());
            let last = self.history.last();
            let done =
                last.is_some_and(|s| s.op_id == "light.aim" && s.params.get("at") == p.get("at"));
            self.aiming.held = Some(done);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_mesh::attribute::{names, AttrType, Domain};

    #[test]
    fn a_smooth_ball_is_shaded_as_a_ball() {
        let mut ball = kreate_mesh::primitives::uv_sphere(1.0, 32, 16);
        let faces = ball.num_faces() as usize;
        ball.attributes_mut()
            .ensure(names::SHADE_SMOOTH, Domain::Face, AttrType::Bool, faces);
        let corners = ball
            .resolved_corner_normals(DEFAULT_AUTO_SMOOTH)
            .into_owned();
        for face in 0..ball.num_faces() {
            let ring = ball.face_verts(face);
            let sum: glam::Vec3 = ring.iter().map(|v| ball.positions()[*v as usize]).sum();
            let middle = sum / ring.len() as f32;
            let off = shading_at(&ball, &corners, face, middle).dot(middle.normalize());
            assert!(off > 0.999, "{face}: {off}");
        }
    }
}
