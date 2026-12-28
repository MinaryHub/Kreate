//! `object.add_hairstyle`: hair for a person's head, ready to hang and move.
//!
//! What it makes is nothing but a hair system called "Hair" on the person,
//! the vertex group of that name, which says where on the scalp hair grows,
//! and a material of its own. All three are open to change after: the
//! Physics tab has the system's settings, the group can be painted, and the
//! person's hair colour colours the material.

use std::sync::Arc;

use kreate_human::Model;
use kreate_math::SceneRgb;
use kreate_mesh::attribute::{AttrData, Domain};
use kreate_scene::document::{Material, MaterialId};
use kreate_scene::physics::soft::group_weights;
use kreate_scene::physics::{ParticleKind, ParticleSettings};
use kreate_scene::skin::weight_layer;
use kreate_scene::{DocMut, Document, MeshId, Object, ObjectId};

use super::human::{is_whole, person, read_line};
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddHairstyle>();
}

/// The hair system a person's hairstyle is, and the group it grows from.
pub const HAIR: &str = "Hair";

/// The style that is no hair.
const NONE: u32 = 4;

/// Whether an object wears a hairstyle.
pub fn has_hair(o: &Object) -> bool {
    let hair = &o.physics.particles;
    hair.iter()
        .any(|s| s.name == HAIR && s.kind == ParticleKind::Hair)
}

/// How wide the scalp is that the styles' lengths are for, metres.
const SCALP: f64 = 0.155;

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AddHairstyleParams {
    /// How it is cut. None takes the hair away again.
    #[param(variants("short", "bob", "long", "curly", "none"))]
    pub style: u32,
    /// How long the hair is. 0 is as long as the style has it.
    #[param(min = 0.0, soft_max = 0.8, unit = "length")]
    pub length: f64,
}

/// Gives the active person hair: strands that hang from the scalp, lie on the
/// head and the shoulders, and move with the body and the wind once physics
/// is baked. The hair it had goes. Where the vertex group "Hair" is painted,
/// it grows; without one the scalp is made one.
pub struct AddHairstyle;

impl Operator for AddHairstyle {
    type Params = AddHairstyleParams;
    fn id() -> &'static str {
        "object.add_hairstyle"
    }
    fn label() -> &'static str {
        "Add Hairstyle"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        ctx.mode.acts_on() == crate::mode::ActsOn::Objects
            && doc
                .selection
                .active
                .is_some_and(|id| person(doc, id).is_some())
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let (id, line) = d
            .selection
            .active
            .and_then(|id| person(d, id))
            .ok_or_else(|| OpError::Failed("select a person".into()))?;
        let made = read_line(line)?;
        let mesh_id = d
            .object(id)
            .and_then(|o| o.mesh())
            .ok_or_else(|| OpError::Failed("the person has no mesh".into()))?;
        if params.style == NONE {
            let Some(o) = d.object_mut(id).filter(|o| has_hair(o)) else {
                return Ok(OpResult::Cancelled);
            };
            let hair = &mut o.physics.particles;
            hair.retain(|s| s.name != HAIR || s.kind != ParticleKind::Hair);
            return Ok(OpResult::Finished);
        }
        let painted = |d: &Document| {
            d.mesh(mesh_id)
                .is_some_and(|m| group_weights(m, HAIR).is_some())
        };
        if !painted(d) {
            if !d.mesh(mesh_id).is_some_and(|m| is_whole(m, &made)) {
                return Err(OpError::Failed(
                    "this person's mesh has been cut or remeshed, and where its scalp was is \
                     not known. Paint a vertex group called \"Hair\" where hair is to grow, \
                     then add the hairstyle again"
                        .into(),
                ));
            }
            grow_on_scalp(d, mesh_id, made.of_model());
        }
        let slot = hair_slot(d, id, mesh_id, made.hair_color);
        let wide = d.mesh(mesh_id).map_or(SCALP, |m| {
            let weights = group_weights(m, HAIR).unwrap_or_default();
            let hairy = m.positions().iter().zip(weights).filter(|(_, w)| **w > 0.5);
            let (lo, hi) = hairy.fold((f32::MAX, f32::MIN), |(lo, hi), (p, _)| {
                (lo.min(p.x), hi.max(p.x))
            });
            f64::from(hi - lo)
        });
        let size = if wide > 0.0 { wide / SCALP } else { 1.0 };
        let hair = style(params, size, slot);
        let Some(o) = d.object_mut(id) else {
            return Ok(OpResult::Cancelled);
        };
        let systems = &mut o.physics.particles;
        match systems.iter_mut().find(|s| s.name == HAIR) {
            Some(had) => *had = hair,
            None => systems.push(hair),
        }
        Ok(OpResult::Finished)
    }
}

/// The settings of a style, on a head `size` times a grown person's.
fn style(params: &AddHairstyleParams, size: f64, slot: u32) -> ParticleSettings {
    let base = ParticleSettings {
        count: 600,
        size: 0.00028,
        hair_dynamic: true,
        hair_children: 30,
        // Back over the crown from a parting, and down.
        hair_comb: [0.0, 4.0, -1.9],
        hair_part: 4.0,
        hair_hold: 0.2,
        hair_volume: 0.15,
        hair_friction: 0.1,
        hair_clump: 0.35,
        hair_frizz: 0.12,
        hair_slot: slot,
        ..ParticleSettings::new(HAIR, ParticleKind::Hair)
    };
    let mut hair = match params.style {
        0 => ParticleSettings {
            hair_length: 0.055, // srgb-exempt: metres
            hair_segments: 7,
            hair_stiffness: 0.45,
            hair_comb: [0.6, 1.4, -0.7],
            hair_level: 0.1,
            hair_random: 0.35,
            ..base
        },
        1 => ParticleSettings {
            hair_length: 0.27,
            hair_segments: 15,
            hair_stiffness: 0.25,
            hair_hold: 0.25,
            hair_volume: 0.25,
            hair_comb: [0.0, 3.0, -1.45],
            hair_part: 3.0,
            hair_level: 1.0,
            hair_random: 0.08,
            ..base
        },
        2 => ParticleSettings {
            hair_length: 0.5,
            hair_segments: 22,
            hair_stiffness: 0.2,
            hair_settle: 80,
            hair_level: 0.7,
            hair_random: 0.15,
            ..base
        },
        _ => ParticleSettings {
            hair_length: 0.3,
            hair_segments: 14,
            hair_stiffness: 0.35,
            hair_volume: 0.35,
            hair_friction: 0.3,
            hair_comb: [0.0, 1.5, -0.6],
            hair_part: 1.0,
            hair_level: 0.7,
            hair_random: 0.2,
            hair_clump: 0.75,
            hair_curl: 0.007,
            hair_curls: 6.0,
            hair_frizz: 0.3,
            ..base
        },
    };
    hair.hair_length *= size;
    hair.hair_curl *= size;
    if params.length > 0.0 && params.length.is_finite() {
        // Curls stay as wide as they were, and longer hair has more.
        let times = params.length / hair.hair_length;
        hair.hair_curls = (hair.hair_curls * times).clamp(1.0, 16.0);
        let pieces = f64::from(hair.hair_segments) * times.sqrt();
        hair.hair_segments = pieces.round().clamp(5.0, 32.0) as u32;
        hair.hair_length = params.length;
    }
    hair
}

/// Makes the group [`HAIR`] of the scalp of a person who is whole.
pub(super) fn grow_on_scalp(d: &mut Document, mesh_id: MeshId, model: Model) {
    let scalp = AttrData::F32(Arc::new(kreate_human::scalp(model)));
    if let Some(mesh) = d.mesh_mut(mesh_id) {
        let layer = weight_layer(HAIR);
        mesh.attributes_mut().insert(&layer, Domain::Point, scalp);
    }
}

/// The slot whose material a person's hair wears: the one its hair has, or a
/// new one with a material of the hair's own.
fn hair_slot(d: &mut Document, id: ObjectId, mesh_id: MeshId, color: [f64; 3]) -> u32 {
    if let Some((slot, _)) = hair_material(d, id, mesh_id) {
        return slot;
    }
    let hair = d.add_material(Material {
        name: HAIR.into(),
        base_color: colour(color),
        roughness: 0.38,
        ..Default::default()
    });
    let mut slots = d.mesh_slots(mesh_id).to_vec();
    slots.push(Some(hair));
    let slot = slots.len() as u32 - 1;
    d.set_mesh_slots(mesh_id, slots);
    slot
}

/// The material a person's hair wears, and its slot, where that is not one of
/// the person's own.
fn hair_material(d: &Document, id: ObjectId, mesh_id: MeshId) -> Option<(u32, MaterialId)> {
    let hair = &d.object(id)?.physics.particles;
    let slot = hair.iter().find(|s| s.name == HAIR)?.hair_slot;
    let theirs = kreate_human::SLOTS.len();
    let worn = d.mesh_slots(mesh_id).get(slot as usize).copied().flatten();
    worn.filter(|_| slot as usize >= theirs).map(|m| (slot, m))
}

/// Colours a person's hair as its hair colour goes from `old` to `new`, unless
/// it was given another by hand.
pub(super) fn dye(d: &mut Document, id: ObjectId, mesh_id: MeshId, old: [f64; 3], new: [f64; 3]) {
    let Some((_, material)) = hair_material(d, id, mesh_id) else {
        return;
    };
    if let Some(m) = d.material_mut(material) {
        if m.base_color == colour(old) {
            m.base_color = colour(new);
        }
    }
}

fn colour(c: [f64; 3]) -> SceneRgb {
    let [r, g, b] = c.map(|x| x as f32);
    SceneRgb::new(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::OperatorRegistry;

    struct Scene {
        r: OperatorRegistry,
        h: History,
        doc: Document,
    }

    impl Scene {
        fn new(person: &str) -> Self {
            let mut r = OperatorRegistry::new();
            crate::register_builtin(&mut r);
            let mut s = Self {
                r,
                h: History::new(),
                doc: Document::new(),
            };
            s.run(&format!("object.add_human({person})")).unwrap();
            s
        }
        fn run(&mut self, line: &str) -> Result<OpResult, OpError> {
            let line = format!("kreate.ops.{line}");
            let call = crate::script::parse_call(&self.r, &line).expect("it reads");
            let ctx = Context::default();
            self.h
                .dispatch(&self.r, &mut self.doc, &ctx, call.op_id, &call.params)
        }
        fn body(&self) -> (ObjectId, MeshId) {
            let active = self.doc.selection.active.expect("active");
            let (id, _) = person(&self.doc, active).expect("a person");
            (id, self.doc.object(id).unwrap().mesh().unwrap())
        }
        fn hair(&self) -> &[ParticleSettings] {
            &self.doc.object(self.body().0).unwrap().physics.particles
        }
        fn dyed(&self) -> SceneRgb {
            let (id, mesh) = self.body();
            let (_, m) = hair_material(&self.doc, id, mesh).expect("a material of its own");
            self.doc.material(m).unwrap().base_color
        }
    }

    #[test]
    fn a_hairstyle_is_hair_on_the_scalp_in_the_hairs_colour() {
        // With its skeleton active, as it is when it has just been added.
        let mut s = Scene::new("skeleton=True, hair_color=(0.4, 0.2, 0.1)");
        let (id, mesh) = s.body();
        let slots = s.doc.mesh_slots(mesh).len();
        s.run("object.add_hairstyle(style=\"long\")").unwrap();
        assert!(has_hair(s.doc.object(id).unwrap()));
        let [hair] = s.hair() else {
            panic!("one system")
        };
        assert_eq!(
            (hair.kind, hair.hair_slot),
            (ParticleKind::Hair, slots as u32)
        );
        assert!((0.45..0.55).contains(&hair.hair_length));
        assert!(group_weights(s.doc.mesh(mesh).unwrap(), HAIR).is_some());
        assert_eq!(s.dyed(), SceneRgb::new(0.4, 0.2, 0.1));

        // Another style takes its place, with no second material.
        s.run("object.add_hairstyle(style=\"bob\", length=20cm)")
            .unwrap();
        assert_eq!(s.hair().len(), 1);
        assert!((s.hair()[0].hair_length - 0.2).abs() < 1e-9);
        assert_eq!(s.doc.mesh_slots(mesh).len(), slots + 1);

        // None takes it off, and there is nothing to take off twice.
        let none = "object.add_hairstyle(style=\"none\")";
        s.run(none).unwrap();
        assert!(s.hair().is_empty());
        assert_eq!(s.run(none).unwrap(), OpResult::Cancelled);
    }

    #[test]
    fn hair_takes_the_colour_the_person_is_given_until_it_has_its_own() {
        let mut s = Scene::new("hair_color=(0.4, 0.2, 0.1)");
        s.run("object.add_hairstyle()").unwrap();
        let set = |s: &mut Scene, colour: &str| {
            let call = format!("object.add_human(hair_color={colour})");
            s.run(&format!("object.human_set(call={call:?})")).unwrap();
        };
        set(&mut s, "(0.1, 0.1, 0.1)");
        assert_eq!(s.dyed(), SceneRgb::new(0.1, 0.1, 0.1));
        let (id, mesh) = s.body();
        let (_, m) = hair_material(&s.doc, id, mesh).unwrap();
        let green = SceneRgb::new(0.0, 0.8, 0.1);
        s.doc.material_mut(m).unwrap().base_color = green;
        set(&mut s, "(0.9, 0.7, 0.3)");
        assert_eq!(s.dyed(), green, "it was coloured by hand");
    }

    #[test]
    fn hair_stays_on_the_scalp_when_the_person_becomes_the_other_model() {
        let mut s = Scene::new("");
        s.run("object.add_hairstyle(style=\"short\")").unwrap();
        s.run("object.human_set(call=\"object.add_human(model=\\\"scanned\\\")\")")
            .unwrap();
        let (_, mesh) = s.body();
        let mesh = s.doc.mesh(mesh).unwrap();
        let on = group_weights(mesh, HAIR).expect("the group");
        assert_eq!(on, &kreate_human::scalp(Model::Scanned)[..]);
        assert_eq!(s.hair().len(), 1);
    }

    #[test]
    fn a_person_cut_up_needs_to_be_told_where_hair_grows() {
        let mut s = Scene::new("");
        let (_, mesh) = s.body();
        *s.doc.mesh_mut(mesh).unwrap() = kreate_mesh::primitives::uv_sphere(1.0, 16, 8);
        let err = s.run("object.add_hairstyle()").unwrap_err().to_string();
        assert!(err.contains("\"Hair\""), "{err}");
        let m = s.doc.mesh_mut(mesh).unwrap();
        let all = AttrData::F32(Arc::new(vec![1.0; m.num_verts() as usize]));
        m.attributes_mut()
            .insert(&weight_layer(HAIR), Domain::Point, all);
        s.run("object.add_hairstyle()").unwrap();
        assert_eq!(s.hair().len(), 1);
    }

    /// Every setting of a hair system has one place in the Physics tab.
    #[test]
    fn every_hair_setting_is_under_one_heading() {
        use super::super::physics::{particle_param_applies, ParticlesSetParams, HAIR_GROUPS};
        let shown: Vec<&str> = HAIR_GROUPS.iter().flat_map(|g| g.1).copied().collect();
        for d in <ParticlesSetParams as kreate_reflect::OpParams>::schema()
            .iter()
            .filter(|d| !d.hidden)
        {
            let there = shown.iter().filter(|n| **n == d.name).count();
            let wanted = d.name != "kind" && particle_param_applies(1, d.name);
            assert_eq!(there, usize::from(wanted), "{}", d.name);
        }
    }
}
