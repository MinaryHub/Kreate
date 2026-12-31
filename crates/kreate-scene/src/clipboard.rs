//! Taking objects out of a document and putting them into another.
//!
//! The two halves of copy and paste. **A fragment is a whole document** — the
//! chosen objects with every datablock they reach: the mesh and its material
//! slots, those materials' images, the light, the camera. That is what lets the
//! fragment go through the same writer the file does, and what lets a paste be
//! replayed from its own bytes long after the objects it came from are gone.
//!
//! Every datablock is *re-added* on the way in, through the same `add_*` the
//! rest of the application uses, so each arrives with a fresh identity. A
//! pasted object is a new object: pasting twice gives two, and neither is the
//! one that was copied.

use std::collections::HashMap;

use crate::document::{ActionId, Document, ImageId, MaterialId, Object, ObjectData, ObjectId};
use kreate_math::DTransform;

impl Document {
    /// A document holding copies of `ids` and everything they reach.
    ///
    /// A parent that is also being taken keeps the relationship; one that is
    /// not has its world placement baked into the copy, so a child copied
    /// without its parent lands where it was rather than where its local
    /// transform alone would put it. Ids that name nothing are skipped.
    pub fn extract_objects(&self, ids: &[ObjectId]) -> Document {
        let mut out = Document::new();
        let taken: Vec<ObjectId> = ids
            .iter()
            .copied()
            .filter(|id| self.object(*id).is_some())
            .collect();
        let mut new_ids: HashMap<ObjectId, ObjectId> = HashMap::new();
        let mut materials: HashMap<MaterialId, MaterialId> = HashMap::new();
        let mut images: HashMap<ImageId, ImageId> = HashMap::new();
        let mut actions: HashMap<ActionId, ActionId> = HashMap::new();

        for id in &taken {
            let Some(object) = self.object(*id) else {
                continue;
            };
            let mut copy = object.clone();
            copy.data = match &object.data {
                ObjectData::Mesh(mesh) => {
                    let Some(data) = self.mesh(*mesh) else {
                        continue;
                    };
                    let new_mesh = out.add_mesh(data.clone());
                    let slots: Vec<Option<MaterialId>> = self
                        .mesh_slots(*mesh)
                        .iter()
                        .map(|slot| {
                            slot.map(|m| {
                                self.copy_material(
                                    m,
                                    &mut out,
                                    &mut materials,
                                    &mut images,
                                    &mut actions,
                                )
                            })
                        })
                        .collect();
                    out.set_mesh_slots(new_mesh, slots);
                    ObjectData::Mesh(new_mesh)
                }
                ObjectData::Light(light) => match self.light(*light) {
                    Some(l) => {
                        let mut l = l.clone();
                        l.action = l
                            .action
                            .and_then(|a| self.copy_action(a, &mut out, &mut actions));
                        l.picture = l
                            .picture
                            .and_then(|i| self.copy_image(i, &mut out, &mut images));
                        ObjectData::Light(out.add_light(l))
                    }
                    None => continue,
                },
                ObjectData::Camera(camera) => match self.camera(*camera) {
                    Some(c) => {
                        let mut c = c.clone();
                        c.action = c
                            .action
                            .and_then(|a| self.copy_action(a, &mut out, &mut actions));
                        ObjectData::Camera(out.add_camera(c))
                    }
                    None => continue,
                },
                ObjectData::Armature(armature) => match self.armature(*armature) {
                    Some(a) => ObjectData::Armature(out.add_armature(a.clone())),
                    None => continue,
                },
                ObjectData::Empty => ObjectData::Empty,
            };
            copy.material_overrides = object
                .material_overrides
                .iter()
                .map(|slot| {
                    slot.map(|m| {
                        self.copy_material(m, &mut out, &mut materials, &mut images, &mut actions)
                    })
                })
                .collect();
            copy.looks = object.looks.named(|m| {
                Some(self.copy_material(m, &mut out, &mut materials, &mut images, &mut actions))
            });
            // The action comes along, once however many copies play it, so
            // two pasted objects sharing a walk cycle still share one.
            copy.action = object
                .action
                .and_then(|a| self.copy_action(a, &mut out, &mut actions));
            copy.nla = object
                .nla
                .iter()
                .filter_map(|s| {
                    let action = self.copy_action(s.action, &mut out, &mut actions)?;
                    Some(crate::nla::NlaStrip {
                        action,
                        ..s.clone()
                    })
                })
                .collect();
            // Parents are settled below, once every copy exists. Until then
            // the copy stands alone at its world placement.
            copy.parent = None;
            copy.parent_bone = None;
            copy.parent_inverse = kreate_math::DAffine3::IDENTITY;
            copy.transform = DTransform::from_affine(self.world_transform(*id));
            let new_id = out.add_object(copy);
            new_ids.insert(*id, new_id);
        }

        // A parent that came along keeps its children: the child's local
        // transform and parent inverse are restored from the source, since the
        // pair is the same pair.
        for id in &taken {
            let Some(object) = self.object(*id) else {
                continue;
            };
            let (Some(parent), Some(new_id)) = (object.parent, new_ids.get(id)) else {
                continue;
            };
            let Some(new_parent) = new_ids.get(&parent) else {
                continue;
            };
            if let Some(copy) = out.object_mut(*new_id) {
                copy.transform = object.transform;
                copy.parent_inverse = object.parent_inverse;
                copy.parent = Some(*new_parent);
                copy.parent_bone = object.parent_bone.clone();
            }
        }
        out.repoint_references(self, &new_ids);
        out
    }

    /// Adds every object of `other` to this document, and returns the new
    /// objects in `other`'s order.
    ///
    /// Each datablock is re-added and so gets a fresh identity; parents inside
    /// `other` are kept as parents inside the result. A name is kept too, and
    /// takes a number only when an object here has it already.
    pub fn merge_from(&mut self, other: &Document) -> Vec<ObjectId> {
        let mut materials: HashMap<MaterialId, MaterialId> = HashMap::new();
        let mut images: HashMap<ImageId, ImageId> = HashMap::new();
        let mut new_ids: HashMap<ObjectId, ObjectId> = HashMap::new();
        let mut actions: HashMap<ActionId, ActionId> = HashMap::new();
        let mut added = Vec::new();

        let source_ids: Vec<ObjectId> = other.objects().map(|(id, _)| id).collect();
        for id in &source_ids {
            let Some(object) = other.object(*id) else {
                continue;
            };
            let mut copy = object.clone();
            copy.data = match &object.data {
                ObjectData::Mesh(mesh) => {
                    let Some(data) = other.mesh(*mesh) else {
                        continue;
                    };
                    let new_mesh = self.add_mesh(data.clone());
                    let slots: Vec<Option<MaterialId>> = other
                        .mesh_slots(*mesh)
                        .iter()
                        .map(|slot| {
                            slot.map(|m| {
                                other.copy_material(
                                    m,
                                    self,
                                    &mut materials,
                                    &mut images,
                                    &mut actions,
                                )
                            })
                        })
                        .collect();
                    self.set_mesh_slots(new_mesh, slots);
                    ObjectData::Mesh(new_mesh)
                }
                ObjectData::Light(light) => match other.light(*light) {
                    Some(l) => {
                        let mut l = l.clone();
                        l.action = l
                            .action
                            .and_then(|a| other.copy_action(a, self, &mut actions));
                        l.picture = l
                            .picture
                            .and_then(|i| other.copy_image(i, self, &mut images));
                        ObjectData::Light(self.add_light(l))
                    }
                    None => continue,
                },
                ObjectData::Camera(camera) => match other.camera(*camera) {
                    Some(c) => {
                        let mut c = c.clone();
                        c.action = c
                            .action
                            .and_then(|a| other.copy_action(a, self, &mut actions));
                        ObjectData::Camera(self.add_camera(c))
                    }
                    None => continue,
                },
                ObjectData::Armature(armature) => match other.armature(*armature) {
                    Some(a) => ObjectData::Armature(self.add_armature(a.clone())),
                    None => continue,
                },
                ObjectData::Empty => ObjectData::Empty,
            };
            copy.material_overrides = object
                .material_overrides
                .iter()
                .map(|slot| {
                    slot.map(|m| {
                        other.copy_material(m, self, &mut materials, &mut images, &mut actions)
                    })
                })
                .collect();
            copy.looks = object.looks.named(|m| {
                Some(other.copy_material(m, self, &mut materials, &mut images, &mut actions))
            });
            copy.action = object
                .action
                .and_then(|a| other.copy_action(a, self, &mut actions));
            copy.nla = object
                .nla
                .iter()
                .filter_map(|s| {
                    let action = other.copy_action(s.action, self, &mut actions)?;
                    Some(crate::nla::NlaStrip {
                        action,
                        ..s.clone()
                    })
                })
                .collect();
            copy.parent = None;
            copy.parent_bone = None;
            let new_id = self.add_object(copy);
            new_ids.insert(*id, new_id);
            added.push(new_id);
        }
        for id in &source_ids {
            let Some(object) = other.object(*id) else {
                continue;
            };
            let (Some(parent), Some(new_id)) = (object.parent, new_ids.get(id)) else {
                continue;
            };
            if let Some(new_parent) = new_ids.get(&parent) {
                if let Some(copy) = self.object_mut(*new_id) {
                    copy.parent = Some(*new_parent);
                    copy.parent_bone = object.parent_bone.clone();
                }
            }
        }
        self.repoint_references(other, &new_ids);
        added
    }

    /// Points the copies' references to other objects — the armature a mesh
    /// follows, the objects its drivers read — at the copies of those
    /// objects. A reference is an identity, and every copy was given a new
    /// one, so left alone it would name whatever happens to hold the old
    /// number here: a skinned character imported into a scene stood in its
    /// rest pose while its bones moved. One whose object did not come along
    /// is let go rather than left to name a stranger.
    fn repoint_references(&mut self, source: &Document, new_ids: &HashMap<ObjectId, ObjectId>) {
        let uids: HashMap<crate::Uid, crate::Uid> = new_ids
            .iter()
            .filter_map(|(old, new)| Some((source.object(*old)?.uid, self.object(*new)?.uid)))
            .collect();
        for new in new_ids.values() {
            let Some(copy) = self.object_mut(*new) else {
                continue;
            };
            copy.skin = copy.skin.and_then(|u| uids.get(&u).copied());
            if !copy.light_links.is_all() {
                copy.light_links = copy.light_links.named(|u| uids.get(&u).copied());
            }
            // A robot's rig keeps the joints that came with it.
            if let Some(crate::robot::RobotPart::Rig { joints }) = &mut copy.robot {
                joints.retain_mut(|j| match uids.get(&j.joint) {
                    Some(u) => {
                        j.joint = *u;
                        true
                    }
                    None => false,
                });
            }
            for variable in copy.drivers.iter_mut().flat_map(|d| d.variables.iter_mut()) {
                if variable.target != crate::Uid::NONE {
                    variable.target = uids
                        .get(&variable.target)
                        .copied()
                        .unwrap_or(crate::Uid::NONE);
                }
            }
            // Everything else that names another object: a cutter, a path,
            // the sketch a body is built from. Left as they were, a pasted
            // plate was still cut by the original's cutter, and a body
            // imported with its sketch came in empty, or built from whatever
            // held the sketch's old number here.
            let re = |u: crate::Uid| uids.get(&u).copied().unwrap_or(crate::Uid::NONE);
            for m in &mut copy.modifiers {
                match &mut m.kind {
                    crate::modifier::ModifierKind::Boolean(b) => b.operand = re(b.operand),
                    crate::modifier::ModifierKind::Shrinkwrap(s) => s.target = re(s.target),
                    crate::modifier::ModifierKind::PathArray(p) => p.path = re(p.path),
                    _ => {}
                }
            }
            for f in &mut copy.features {
                f.repoint(|u| uids.get(&u).copied());
            }
            if let Some(p) = &mut copy.path {
                p.curve = re(p.curve);
            }
            for c in &mut copy.pose.constraints {
                c.target_object = c.target_object.and_then(|u| uids.get(&u).copied());
            }
            // A mate without the part it is against is no mate.
            copy.mate = copy.mate.and_then(|mut m| {
                m.target = *uids.get(&m.target)?;
                Some(m)
            });
            for s in &mut copy.physics.particles {
                s.instance = s.instance.and_then(|u| uids.get(&u).copied());
            }
            if let Some(d) = copy.drawing.as_deref_mut() {
                for p in &mut d.projections {
                    p.source = re(p.source);
                }
            }
        }
    }

    /// A material of `other`'s, here with the images it reaches: the one that
    /// was brought before, if nobody has changed it, or a copy.
    pub fn bring_material(&mut self, other: &Document, id: MaterialId) -> Option<MaterialId> {
        // An image has another number in another document: told by its name.
        let told = |doc: &Document, m: &crate::Material| {
            let mut m = m.clone();
            m.uid = crate::Uid::NONE;
            m.linkage = crate::Linkage::Local;
            let mut images: Vec<Option<ImageId>> = crate::MaterialMap::ALL
                .map(|map| std::mem::take(m.map_mut(map)))
                .to_vec();
            if let Some(nodes) = &mut m.graph {
                images.extend(nodes.images().into_iter().map(Some));
                nodes.remap_images(&mut |_| None);
            }
            let named = |id: Option<ImageId>| doc.image(id?).map(|i| i.name.clone());
            (m, images.into_iter().map(named).collect::<Vec<_>>())
        };
        let wanted = told(other, other.material(id)?);
        let there = self
            .materials()
            .find(|(_, m)| told(self, m) == wanted)
            .map(|(id, _)| id);
        if there.is_some() {
            return there;
        }
        let made = other.copy_material(
            id,
            self,
            &mut HashMap::new(),
            &mut HashMap::new(),
            &mut HashMap::new(),
        );
        if let Some(m) = self.material_mut(made) {
            m.linkage = crate::Linkage::Local;
        }
        Some(made)
    }

    /// Copies one of this document's materials into `into`, once.
    ///
    /// Through the maps, so a material shared by two slots is one material in
    /// the result — the same sharing the source had — and so is its image.
    fn copy_material(
        &self,
        id: MaterialId,
        into: &mut Document,
        materials: &mut HashMap<MaterialId, MaterialId>,
        images: &mut HashMap<ImageId, ImageId>,
        actions: &mut HashMap<ActionId, ActionId>,
    ) -> MaterialId {
        if let Some(done) = materials.get(&id) {
            return *done;
        }
        let mut material = self.material(id).cloned().unwrap_or_default();
        // Every map, through the one image table: a file used as both the
        // colour and the roughness is one image in the result, as it was here.
        let mut carry = |image| self.copy_image(image, into, images);
        for map in crate::document::MaterialMap::ALL {
            let slot = material.map_mut(map);
            *slot = slot.and_then(&mut carry);
        }
        // And the graph's own image nodes, through the same table.
        if let Some(graph) = &mut material.graph {
            graph.remap_images(&mut carry);
        }
        // Its action, through the same table, so a material and the lamp
        // beside it sharing one blink still share it in the paste.
        material.action = material
            .action
            .and_then(|a| self.copy_action(a, into, actions));
        let new_id = into.add_material(material);
        materials.insert(id, new_id);
        new_id
    }

    /// Copies one of this document's images into `into`, once.
    fn copy_image(
        &self,
        id: ImageId,
        into: &mut Document,
        images: &mut HashMap<ImageId, ImageId>,
    ) -> Option<ImageId> {
        if let Some(done) = images.get(&id) {
            return Some(*done);
        }
        let copied = into.add_image(self.image(id)?.clone());
        images.insert(id, copied);
        Some(copied)
    }

    /// Copies one of this document's actions into `into`, once.
    fn copy_action(
        &self,
        id: ActionId,
        into: &mut Document,
        actions: &mut HashMap<ActionId, ActionId>,
    ) -> Option<ActionId> {
        if let Some(done) = actions.get(&id) {
            return Some(*done);
        }
        let made = into.add_action(self.action(id)?.clone());
        actions.insert(id, made);
        Some(made)
    }
}

// An `Object` clone keeps the source's identity in its `uid` field; `add_object`
// overwrites it, which is what makes a paste a new object. Stated here so the
// reader of `extract_objects` does not have to go and check.
#[allow(dead_code)]
fn _uid_is_reissued_on_add(_: &Object) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Image, Light, LightKind, Material, PixelFormat};
    use kreate_math::DVec3;

    fn cube(doc: &mut Document, name: &str) -> ObjectId {
        doc.add_mesh_object(name, kreate_mesh::primitives::cube(2.0))
    }

    #[test]
    fn a_fragment_holds_the_objects_and_what_they_reach() {
        let mut doc = Document::new();
        let a = cube(&mut doc, "A");
        let _b = cube(&mut doc, "B");
        let image = doc.add_image(Image::new("Bricks", 4, 4, PixelFormat::Rgba8));
        let material = doc.add_material(Material {
            name: "Brick".into(),
            base_color_image: Some(image),
            ..Default::default()
        });
        let mesh = doc.object(a).unwrap().mesh().unwrap();
        doc.set_mesh_slots(mesh, vec![Some(material)]);

        let fragment = doc.extract_objects(&[a]);
        assert_eq!(fragment.object_count(), 1, "only A was asked for");
        assert_eq!(fragment.mesh_count(), 1);
        assert_eq!(fragment.material_count(), 1, "A's material came along");
        assert_eq!(fragment.image_count(), 1, "and the material's image");
        let (_, copied) = fragment.objects().next().unwrap();
        assert_eq!(copied.name, "A");
        let copied_mesh = copied.mesh().unwrap();
        let slot = fragment.mesh_slots(copied_mesh)[0].expect("the slot is filled");
        assert_eq!(fragment.material(slot).unwrap().name, "Brick");
        assert!(fragment.material(slot).unwrap().base_color_image.is_some());
    }

    #[test]
    fn pasting_makes_new_objects_and_leaves_the_originals_alone() {
        let mut doc = Document::new();
        let a = cube(&mut doc, "A");
        let fragment = doc.extract_objects(&[a]);
        let before = doc.object_count();
        let pasted = doc.merge_from(&fragment);
        assert_eq!(pasted.len(), 1);
        assert_eq!(doc.object_count(), before + 1);
        assert_ne!(pasted[0], a);
        assert_ne!(
            doc.object_uid(pasted[0]),
            doc.object_uid(a),
            "a paste is a new identity"
        );
        assert_eq!(doc.object(pasted[0]).unwrap().name, "A.001");
        assert_eq!(
            doc.object(a).unwrap().name,
            "A",
            "the original kept its name"
        );
        // And its own mesh: editing the paste must not edit the original.
        assert_ne!(
            doc.object(pasted[0]).unwrap().mesh(),
            doc.object(a).unwrap().mesh()
        );
    }

    /// A plate copied with its cutter is cut by the copy of the cutter, not
    /// by the original; copied without it, by nothing rather than by
    /// whatever holds the cutter's number where it lands.
    #[test]
    fn a_pasted_boolean_is_cut_by_the_pasted_cutter() {
        use crate::modifier::{BooleanModifier, ModifierInstance, ModifierKind};
        use kreate_mesh::modifiers::BooleanOp;
        let mut doc = Document::new();
        let plate = cube(&mut doc, "Plate");
        let cutter = cube(&mut doc, "Cutter");
        let cutter_uid = doc.object(cutter).unwrap().uid;
        doc.object_mut(plate)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Boolean(
                BooleanModifier {
                    operand: cutter_uid,
                    op: BooleanOp::Difference,
                },
            )));
        let operand_of = |doc: &Document, id| match &doc.object(id).unwrap().modifiers[0].kind {
            ModifierKind::Boolean(b) => b.operand,
            other => panic!("{other:?}"),
        };

        let both = doc.extract_objects(&[plate, cutter]);
        let pasted = doc.merge_from(&both);
        let new_plate = *pasted
            .iter()
            .find(|id| doc.object(**id).unwrap().name.starts_with("Plate"))
            .unwrap();
        let new_cutter = *pasted
            .iter()
            .find(|id| doc.object(**id).unwrap().name.starts_with("Cutter"))
            .unwrap();
        assert_eq!(
            operand_of(&doc, new_plate),
            doc.object(new_cutter).unwrap().uid,
            "the copy's cutter"
        );
        assert_eq!(
            operand_of(&doc, plate),
            cutter_uid,
            "the original untouched"
        );

        let alone = doc.extract_objects(&[plate]);
        let mut elsewhere = Document::new();
        let landed = elsewhere.merge_from(&alone);
        assert_eq!(operand_of(&elsewhere, landed[0]), crate::Uid::NONE);
    }

    #[test]
    fn an_image_inside_a_node_group_comes_along_as_the_copys_own() {
        use crate::shader::{Node, NodeGroup, NodeKind, ShaderGraph};
        let mut doc = Document::new();
        let a = cube(&mut doc, "A");
        let image = doc.add_image(Image::new("Bricks", 4, 4, PixelFormat::Rgba8));
        let mut graph = ShaderGraph::for_material(&Material::default());
        let folded = |nodes| {
            NodeKind::Group(Box::new(NodeGroup {
                name: "G".into(),
                nodes,
                links: Vec::new(),
                inputs: Vec::new(),
                outputs: Vec::new(),
            }))
        };
        // A group in a group, as folding twice makes.
        let inner = folded(vec![Node::new("Image", NodeKind::image(Some(image)))]);
        let outer = folded(vec![Node::new("Inner", inner)]);
        graph.nodes.push(Node::new("Outer", outer));
        let material = doc.add_material(Material {
            graph: Some(graph),
            ..Default::default()
        });
        let mesh = doc.object(a).unwrap().mesh().unwrap();
        doc.set_mesh_slots(mesh, vec![Some(material)]);

        // Somewhere the first image is somebody else's.
        let mut elsewhere = Document::new();
        elsewhere.add_image(Image::new("Stranger", 4, 4, PixelFormat::Rgba8));
        let landed = elsewhere.merge_from(&doc.extract_objects(&[a]));
        let held = elsewhere.material_id_at(landed[0], 0).unwrap();
        let images = elsewhere.material(held).unwrap().images();
        assert_eq!(images.len(), 1);
        assert_eq!(elsewhere.image(images[0]).unwrap().name, "Bricks");
    }

    /// A bone that follows an object, and a ring turned about one, follow the
    /// copy of it — or nothing, where it did not come.
    #[test]
    fn a_pasted_constraint_and_ring_name_the_pasted_objects() {
        let mut doc = Document::new();
        let armature = doc.add_armature(crate::armature::Armature::new("Rig"));
        let rig = doc.add_object(Object::new("Rig", ObjectData::Armature(armature)));
        let body = cube(&mut doc, "Body");
        let goal = cube(&mut doc, "Goal");
        let uid = doc.object_uid(goal);
        doc.object_mut(rig)
            .unwrap()
            .pose
            .constraints
            .push(crate::armature::BoneConstraint {
                bone: "Hand".into(),
                kind: crate::armature::ConstraintKind::ChildOf,
                target: String::new(),
                target_object: uid,
                influence: 1.0,
                enabled: true,
            });
        doc.object_mut(body).unwrap().features = vec![crate::feature::Feature {
            shape: crate::feature::Shape::Circular {
                of: Vec::new(),
                count: 3,
                axis: 2,
                angle: 0.0,
                around: uid,
            },
            sketch: crate::Uid::NONE,
            seeds: Vec::new(),
            operation: crate::feature::Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        }];
        let named = |doc: &Document, rig: ObjectId, body: ObjectId| {
            let ring = match doc.object(body).unwrap().features[0].shape {
                crate::feature::Shape::Circular { around, .. } => around,
                _ => unreachable!(),
            };
            let bone = doc.object(rig).unwrap().pose.constraints[0].target_object;
            (bone, ring)
        };
        let mut scene = Document::new();
        for name in ["A", "B", "C"] {
            cube(&mut scene, name);
        }
        let all = scene.merge_from(&doc.extract_objects(&[rig, body, goal]));
        let own = scene.object_uid(all[2]);
        assert_ne!(own, uid, "the fixture must give it a new number");
        assert_eq!(named(&scene, all[0], all[1]), (own, own));
        let some = scene.merge_from(&doc.extract_objects(&[rig, body]));
        assert_eq!(named(&scene, some[0], some[1]), (None, None));
    }

    #[test]
    fn a_shared_material_is_shared_in_the_paste_too() {
        let mut doc = Document::new();
        let a = cube(&mut doc, "A");
        let b = cube(&mut doc, "B");
        let material = doc.add_material(Material::default());
        for id in [a, b] {
            let mesh = doc.object(id).unwrap().mesh().unwrap();
            doc.set_mesh_slots(mesh, vec![Some(material)]);
        }
        let fragment = doc.extract_objects(&[a, b]);
        assert_eq!(
            fragment.material_count(),
            1,
            "one material, not one per object"
        );
        let pasted = doc.merge_from(&fragment);
        let m0 = doc.material_id_at(pasted[0], 0);
        let m1 = doc.material_id_at(pasted[1], 0);
        assert_eq!(m0, m1, "the two pastes share as the two originals did");
        assert_ne!(m0, Some(material), "and it is not the original's");
    }

    #[test]
    fn a_child_copied_with_its_parent_keeps_it_and_one_copied_alone_keeps_its_place() {
        let mut doc = Document::new();
        let parent = cube(&mut doc, "Parent");
        doc.object_mut(parent).unwrap().transform.translation = DVec3::new(5.0, 0.0, 0.0);
        let child = cube(&mut doc, "Child");
        doc.object_mut(child).unwrap().transform.translation = DVec3::new(1.0, 0.0, 0.0);
        doc.set_parent(child, Some(parent)).unwrap();
        let world_before = doc.world_transform(child).translation;

        // Both: the pair survives.
        let both = doc.extract_objects(&[parent, child]);
        let pasted = doc.merge_from(&both);
        let new_child = pasted[1];
        assert_eq!(doc.object(new_child).unwrap().parent, Some(pasted[0]));
        assert!((doc.world_transform(new_child).translation - world_before).length() < 1e-9);

        // Alone: no parent, but where it was.
        let alone = doc.extract_objects(&[child]);
        let pasted = doc.merge_from(&alone);
        assert_eq!(doc.object(pasted[0]).unwrap().parent, None);
        assert!((doc.world_transform(pasted[0]).translation - world_before).length() < 1e-9);
    }

    #[test]
    fn a_lamp_and_a_camera_paste_with_their_datablocks() {
        let mut doc = Document::new();
        let light = doc.add_light(Light::of_kind("Bulb", LightKind::BULB));
        let lamp = doc.add_object(Object::new("Lamp", ObjectData::Light(light)));
        let cam = doc.add_camera(crate::Camera::new("Cam"));
        let camera = doc.add_object(Object::new("Camera", ObjectData::Camera(cam)));
        let fragment = doc.extract_objects(&[lamp, camera]);
        let pasted = doc.merge_from(&fragment);
        assert!(matches!(doc.object(pasted[0]).unwrap().data, ObjectData::Light(l) if l != light));
        assert!(matches!(doc.object(pasted[1]).unwrap().data, ObjectData::Camera(c) if c != cam));
    }

    #[test]
    fn ids_that_name_nothing_are_skipped() {
        // A stale id: one that named an object this document has since
        // deleted. (An id from a *different* document is not a test of this —
        // arena ids are slot and generation, and two fresh documents hand out
        // the same first id.)
        let mut doc = Document::new();
        let a = cube(&mut doc, "A");
        let gone = cube(&mut doc, "Gone");
        doc.remove_object(gone);
        assert!(doc.object(gone).is_none(), "the fixture's id must be stale");
        let fragment = doc.extract_objects(&[gone, a]);
        assert_eq!(fragment.object_count(), 1);
    }

    #[test]
    fn a_skinned_mesh_follows_its_own_rig_into_a_scene() {
        // The source's uids are small numbers the scene has already handed
        // out to something else: the case an import into a scene with a cube
        // in it is.
        let mut file = Document::new();
        let armature = file.add_armature(crate::armature::Armature::new("Rig"));
        let rig = file.add_object(Object::new("Rig", ObjectData::Armature(armature)));
        let body = cube(&mut file, "Body");
        let rig_uid = file.object_uid(rig);
        file.object_mut(body).unwrap().skin = rig_uid;
        let mut driver = crate::driver::Driver::new("location", 0, "x");
        let mut x = crate::driver::DriverVariable::new("x");
        x.target = rig_uid.unwrap();
        driver.variables.push(x);
        file.object_mut(body).unwrap().drivers.push(driver);

        let mut scene = Document::new();
        for name in ["A", "B", "C"] {
            cube(&mut scene, name);
        }
        let added = scene.merge_from(&file);
        let new_rig = scene.object_uid(added[0]);
        let new_body = scene.object(added[1]).unwrap();
        assert_ne!(
            new_rig, rig_uid,
            "the fixture must give the rig a new number"
        );
        assert_eq!(new_body.skin, new_rig);
        assert_eq!(Some(new_body.drivers[0].variables[0].target), new_rig);

        // Copied without its rig, it follows nothing rather than a stranger.
        let alone = file.extract_objects(&[body]);
        let (_, copy) = alone.objects().next().unwrap();
        assert_eq!(copy.skin, None);
        assert_eq!(copy.drivers[0].variables[0].target, crate::Uid::NONE);
    }

    #[test]
    fn a_material_is_brought_once_and_again_when_it_was_changed() {
        let mut from = Document::new();
        let image = from.add_image(Image::new("Planks", 4, 4, PixelFormat::Rgba8));
        let id = from.add_material(Material {
            name: "Floor".into(),
            base_color_image: Some(image),
            ..Default::default()
        });
        let mut to = Document::new();
        // Another image first, so that the numbers differ.
        to.add_image(Image::new("Stranger", 4, 4, PixelFormat::Rgba8));
        let first = to.bring_material(&from, id).unwrap();
        let held = to.material(first).unwrap().base_color_image.unwrap();
        assert_eq!(to.image(held).unwrap().name, "Planks");
        assert_eq!(to.bring_material(&from, id), Some(first));
        to.material_mut(first).unwrap().roughness = 0.1;
        let second = to.bring_material(&from, id).unwrap();
        assert_ne!(first, second);
        assert_eq!(to.materials().count(), 2);
    }
}
