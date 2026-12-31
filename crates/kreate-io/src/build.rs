//! Turning a read scene into a document.
//!
//! The step that did not exist: an [`ImportScene`] became a list of
//! `(name, MeshData)` pairs, every one of them placed at the origin, and a
//! light could not be imported at all because a light *is* a placement and
//! there was nowhere to put one.
//!
//! Here rather than in the application, because it is the other half of the
//! fidelity contract §5.7 asks for: what a file said and what the document ends
//! up holding are compared in tests, and a conversion living in the shell could
//! not be.

use crate::ir::{
    ExportNode, ExportScene, ImportCamera, ImportImage, ImportLight, ImportLightKind,
    ImportMaterial, ImportNodeData, ImportScene, LossyNote,
};
use kreate_scene::document::{ImageId, MaterialId, Object, ObjectData, ObjectId};
use kreate_scene::{ColorSpace, Document, MaterialMap};

/// What was lost or guessed while building the document.
///
/// Returned rather than logged, for the same reason [`crate::ir::LossyNote`] is:
/// a fidelity contract that reports into a log is a contract nothing can test.
#[derive(Clone, Debug, PartialEq)]
pub enum BuildNote {
    /// A node named a parent that is not in the file, or a chain that loops.
    /// The node is placed at the root with its own transform.
    BrokenParent { node: String },
    /// A node pointed at a mesh, light or camera the file does not contain.
    MissingData { node: String },
    /// A spot's cone came through; its blend was derived from the two angles
    /// glTF writes, which is not the same parameterisation.
    ConeBlend { light: String },
    /// A material named a texture that is not in the file, or one that could
    /// not be read. The slot is left empty.
    MissingImage { material: String },
    /// A second clip moved a node the first had already given an action. An
    /// object plays one action, so the later clip came in as a muted NLA
    /// strip, there to be switched on.
    LaterClip { animation: String, node: String },
    /// Something hung from a joint, which is a bone here and not an object:
    /// it was parented to the armature instead, and no longer follows the
    /// bone.
    HungFromJoint { node: String },
    /// What the reader itself could not keep, or had to assume.
    Read(crate::LossyNote),
}

/// Adds everything in `scene` to `doc`, placed as the file placed it.
///
/// Returns the objects it made, in node order, so a caller can select what it
/// just imported.
pub fn build_into(scene: &ImportScene, doc: &mut Document) -> (Vec<ObjectId>, Vec<BuildNote>) {
    let mut notes = Vec::new();

    // The datablocks first, because a node refers to one by index and a
    // document refers to one by id.
    let materials = build_materials(scene, doc, &mut notes);

    // The world's light: its picture, on the active world (made if there is
    // none).
    if let Some(env) = &scene.environment {
        match crate::image_import::load_image(&env.bytes, &env.name, kreate_scene::ColorSpace::Srgb)
        {
            Ok(image) => {
                let image = doc.add_image(image);
                let world = match doc.active_world() {
                    Some(w) => w,
                    None => {
                        let w = doc.add_world(kreate_scene::World::new("World"));
                        doc.set_active_world(Some(w));
                        w
                    }
                };
                if let Some(world) = doc.world_mut(world) {
                    world.background = kreate_scene::Background::Image(image);
                    world.strength = env.strength as f64;
                }
            }
            Err(_) => notes.push(BuildNote::MissingData {
                node: format!("the environment picture {}", env.name),
            }),
        }
    }

    // A face in the file names a material in the *file's* table; a face in the
    // document names a slot in its *mesh's* list (§7.5). So each mesh gets the
    // materials it actually uses as its slots, in the order of their file
    // numbers, and its faces are renumbered into that list. Handing every mesh
    // the whole table would work and would give a one-material prop fifty
    // empty-looking slots in a file with fifty materials.
    let mut working = scene.clone();
    let mut slot_lists: Vec<Vec<Option<MaterialId>>> = Vec::with_capacity(working.meshes.len());
    for mesh in &mut working.meshes {
        let Some(faces) = &mut mesh.face_materials else {
            slot_lists.push(Vec::new());
            continue;
        };
        let mut used: Vec<i32> = faces.iter().copied().filter(|m| *m >= 0).collect();
        used.sort_unstable();
        used.dedup();
        for face in faces.iter_mut() {
            *face = used
                .binary_search(face)
                .map(|slot| slot as i32)
                .unwrap_or(-1);
        }
        slot_lists.push(
            used.iter()
                .map(|m| materials.get(*m as usize).copied())
                .collect(),
        );
    }
    let meshes: Vec<_> = {
        let mut out = Vec::with_capacity(working.meshes.len());
        let (converted, _) = working.into_mesh_data();
        for ((_, mesh), slots) in converted.into_iter().zip(slot_lists) {
            let id = doc.add_mesh(mesh);
            if !slots.is_empty() {
                doc.set_mesh_slots(id, slots);
            }
            out.push(id);
        }
        out
    };

    // Shape keys: each morph target a `shape:<name>` layer, its offsets put
    // through the axis change and the unit the positions went through.
    for (m, targets) in scene.vertex_morphs.iter().enumerate() {
        let Some(data) = meshes.get(m).and_then(|id| doc.mesh_mut(*id)) else {
            continue;
        };
        let n = data.num_verts() as usize;
        let to_kreate = scene.source.to_kreate_matrix();
        for (name, offsets) in targets {
            if offsets.len() != n {
                continue;
            }
            let moved: Vec<glam::Vec3> = offsets.iter().map(|d| to_kreate * *d).collect();
            data.attributes_mut().insert(
                &kreate_scene::shape::layer(name),
                kreate_mesh::attribute::Domain::Point,
                kreate_mesh::attribute::AttrData::F32x3(std::sync::Arc::new(moved)),
            );
        }
    }

    let lights: Vec<_> = scene
        .lights
        .iter()
        .map(|light| {
            let kind = match light.kind {
                ImportLightKind::Point => kreate_scene::LightKind::Point {
                    // The file says nothing about how big the bulb is, and a
                    // source of no size casts a shadow nothing real casts. The
                    // datablock's own default is what a lamp looks like.
                    radius: match kreate_scene::LightKind::BULB {
                        kreate_scene::LightKind::Point { radius } => radius,
                        _ => 0.0,
                    },
                },
                ImportLightKind::Directional => kreate_scene::LightKind::SUN,
                ImportLightKind::Area {
                    width,
                    height,
                    round,
                } => kreate_scene::LightKind::Area {
                    shape: if round {
                        kreate_scene::AreaShape::Disc {
                            radius: width as f64 * 0.5,
                        }
                    } else {
                        kreate_scene::AreaShape::Rect {
                            width: width as f64,
                            height: height as f64,
                        }
                    },
                    spread: std::f64::consts::PI,
                },
                ImportLightKind::Spot { inner, outer } => {
                    notes.push(BuildNote::ConeBlend {
                        light: light.name.clone(),
                    });
                    kreate_scene::LightKind::Spot {
                        radius: 0.05,
                        // glTF writes half-angles; the datablock stores the
                        // full cone, which is what a cone is called everywhere
                        // a person meets one.
                        cone_angle: (outer * 2.0) as f64,
                        // And a blend as the fraction of the cone that fades,
                        // which glTF expresses as a second angle instead. The
                        // two parameterisations carry the same shape and the
                        // conversion is exact in both directions.
                        blend: if outer > 0.0 {
                            ((outer - inner) / outer).clamp(0.0, 1.0) as f64
                        } else {
                            0.0
                        },
                    }
                }
            };
            let mut out = kreate_scene::Light::of_kind(light.name.clone(), kind);
            out.intensity = light.intensity as f64;
            // Linear on both sides: glTF's colour is a tint in linear space and
            // so is the datablock's, so this is a copy and not a decode.
            out.color = kreate_math::SceneRgb::new(light.color[0], light.color[1], light.color[2]);
            doc.add_light(out)
        })
        .collect();

    let cameras: Vec<_> = scene
        .cameras
        .iter()
        .map(|camera| {
            let mut out = kreate_scene::Camera::new(camera.name.clone());
            match (camera.fov_y, camera.ortho_width) {
                (Some(fov), _) => {
                    out.projection = kreate_scene::Projection::Perspective;
                    // The file says an angle and the datablock stores a lens.
                    // The sensor is the datablock's own — a file that writes a
                    // field of view is not saying anything about a sensor, and
                    // the focal length that follows is the one that gives that
                    // angle on the sensor the document has.
                    out.focal_length_mm = (out.sensor_height_mm * 0.5) / (fov as f64 * 0.5).tan();
                }
                (None, Some(width)) => {
                    out.projection = kreate_scene::Projection::Orthographic;
                    out.ortho_scale = (width * scene.source.unit_scale) as f64;
                }
                (None, None) => {}
            }
            out.clip_near = (camera.clip_near * scene.source.unit_scale) as f64;
            if let Some(far) = camera.clip_far {
                out.clip_far = (far * scene.source.unit_scale) as f64;
            }
            doc.add_camera(out)
        })
        .collect();

    // A file with no hierarchy at all — OBJ, STL — still has meshes, and they
    // belong at the origin because that is where the file put them. Inventing a
    // node each would claim a structure the file does not have.
    if scene.nodes.is_empty() {
        let made = meshes
            .iter()
            .zip(&scene.meshes)
            .map(|(id, mesh)| doc.add_object(Object::new(mesh.name.clone(), ObjectData::Mesh(*id))))
            .collect();
        return (made, notes);
    }

    // Joints become bones, not objects: each skin is an armature.
    let rigs = build_armatures(scene, doc);
    let rig_of_joint = |node: usize| rigs.iter().find(|r| r.joints.contains(&node));
    let mut next_feature_order = kreate_scene::feature::next_order(doc);

    let made: Vec<Option<ObjectId>> = scene
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            if rig_of_joint(index).is_some() {
                return None;
            }
            let mut imported_brep: Option<Vec<u8>> = None;
            let data = match node.data {
                ImportNodeData::Mesh(i) => match meshes.get(i) {
                    Some(id) => {
                        if let Some(Some(brep)) = scene.mesh_breps.get(i) {
                            if !brep.is_empty() {
                                imported_brep = Some(brep.clone());
                            }
                        }
                        ObjectData::Mesh(*id)
                    }
                    None => {
                        notes.push(BuildNote::MissingData {
                            node: node.name.clone(),
                        });
                        ObjectData::Empty
                    }
                },
                ImportNodeData::Light(i) => match lights.get(i) {
                    Some(id) => ObjectData::Light(*id),
                    None => {
                        notes.push(BuildNote::MissingData {
                            node: node.name.clone(),
                        });
                        ObjectData::Empty
                    }
                },
                ImportNodeData::Camera(i) => match cameras.get(i) {
                    Some(id) => ObjectData::Camera(*id),
                    None => {
                        notes.push(BuildNote::MissingData {
                            node: node.name.clone(),
                        });
                        ObjectData::Empty
                    }
                },
                ImportNodeData::Empty => ObjectData::Empty,
            };
            // Placed at the origin for now. The transforms go on *after* the
            // parents, and the order is load-bearing: `set_parent` remembers
            // where the object was so that reparenting does not move it, which
            // is right when a user drags one thing onto another and wrong here.
            // A file's child transform is relative to its parent already.
            //
            // Parenting everything while it is still at the origin makes that
            // memory an identity, and then the transforms mean what the file
            // meant.
            let mut object = Object::new(node.name.clone(), data);
            object.robot = node.robot.clone();
            object.visible = !node.hidden;
            if let Some(brep) = imported_brep {
                let order = next_feature_order;
                next_feature_order += 1;
                object.features.push(kreate_scene::feature::Feature {
                    shape: kreate_scene::feature::Shape::ImportedBrep { brep },
                    sketch: kreate_scene::Uid::NONE,
                    seeds: Vec::new(),
                    operation: kreate_scene::feature::Operation::Join,
                    order,
                    suppressed: false,
                    name: node.name.clone(),
                });
            }
            Some(doc.add_object(object))
        })
        .collect();

    for (index, node) in scene.nodes.iter().enumerate() {
        let Some(Some(child_id)) = made.get(index) else {
            continue;
        };
        // A skinned mesh hangs from its armature, placed where its node is
        // in the world — the space its armature's bones were built in.
        if let Some(rig) = node.skin.and_then(|s| rigs.iter().find(|r| r.skin == s)) {
            let _ = doc.set_parent(*child_id, Some(rig.object));
            continue;
        }
        let Some(parent) = node.parent else { continue };
        let parent_id = match made.get(parent) {
            Some(Some(p)) => Some(*p),
            Some(None) => {
                let rig = rig_of_joint(parent).map(|r| r.object);
                notes.push(BuildNote::HungFromJoint {
                    node: node.name.clone(),
                });
                rig
            }
            None => None,
        };
        let Some(parent_id) = parent_id else {
            notes.push(BuildNote::BrokenParent {
                node: node.name.clone(),
            });
            continue;
        };
        // `set_parent` refuses a cycle, which a file can express and this
        // cannot fix. Refused means the node stays at the root with its own
        // transform, which is the honest partial answer.
        if doc.set_parent(*child_id, Some(parent_id)).is_err() {
            notes.push(BuildNote::BrokenParent {
                node: node.name.clone(),
            });
        }
    }

    // And now the placements, with every parent link already in place.
    for (index, node) in scene.nodes.iter().enumerate() {
        let Some(Some(id)) = made.get(index) else {
            continue;
        };
        if node.skin.is_some_and(|s| rigs.iter().any(|r| r.skin == s)) {
            if let (Some(world), Some(object)) = (scene.world_transform(index), doc.object_mut(*id))
            {
                object.transform = to_transform(world);
            }
            continue;
        }
        if let Some(object) = doc.object_mut(*id) {
            object.transform = to_transform(scene.stand(index));
            // A joint rests where the file put it.
            if let Some(kreate_scene::robot::RobotPart::Joint(j)) = &mut object.robot {
                j.rest = object.transform;
            }
        }
    }

    // Bound: the weights as the bones' vertex groups, and the mesh following
    // its armature.
    let mut warped: std::collections::HashSet<kreate_scene::document::MeshId> =
        std::collections::HashSet::new();
    for (index, node) in scene.nodes.iter().enumerate() {
        let (Some(Some(id)), ImportNodeData::Mesh(m)) = (made.get(index), node.data) else {
            continue;
        };
        let Some(rig) = node.skin.and_then(|s| rigs.iter().find(|r| r.skin == s)) else {
            continue;
        };
        let (Some(Some(skin)), Some(mesh)) = (scene.vertex_skins.get(m), meshes.get(m)) else {
            continue;
        };
        let rig_uid = doc.object(rig.object).map(|o| o.uid);
        if let Some(warp) = rig.mesh_warp.filter(|_| warped.insert(*mesh)) {
            if let Some(data) = doc.mesh_mut(*mesh) {
                for p in data.positions_mut() {
                    *p = warp.transform_point3(p.as_dvec3()).as_vec3();
                }
                // Authored normals, by the inverse transpose, as normals go.
                let turn = warp.matrix3.inverse().transpose();
                let name = kreate_mesh::attribute::names::CUSTOM_NORMAL;
                if let Some(layer) = data.attributes_mut().remove(name) {
                    let turned = match &layer.data {
                        kreate_mesh::attribute::AttrData::F32x3(v) => {
                            kreate_mesh::attribute::AttrData::F32x3(std::sync::Arc::new(
                                v.iter()
                                    .map(|n| (turn * n.as_dvec3()).normalize_or_zero().as_vec3())
                                    .collect(),
                            ))
                        }
                        other => other.clone(),
                    };
                    data.attributes_mut().insert(name, layer.domain, turned);
                }
            }
        }
        if let Some(data) = doc.mesh_mut(*mesh) {
            let n = data.num_verts() as usize;
            for (k, bone) in rig.bone_names.iter().enumerate() {
                let layer = kreate_scene::skin::weight_layer(bone);
                if data.attributes().get_f32(&layer).is_some() {
                    continue;
                }
                let mut w = vec![0.0f32; n];
                for (v, slot) in w.iter_mut().enumerate() {
                    if let (Some(j), Some(wt)) = (skin.joints.get(v), skin.weights.get(v)) {
                        for i in 0..4 {
                            if j[i] as usize == k {
                                *slot += wt[i];
                            }
                        }
                    }
                }
                data.attributes_mut().insert(
                    &layer,
                    kreate_mesh::attribute::Domain::Point,
                    kreate_mesh::attribute::AttrData::F32(std::sync::Arc::new(w)),
                );
            }
        }
        // Where the binds were read against: its joints place it.
        let _ = doc.set_parent(*id, None);
        if let Some(object) = doc.object_mut(*id) {
            object.transform = to_transform(rig.mesh_place);
            object.skin = rig_uid;
        }
    }

    // A mesh hung from a joint — a robot's plates, a skeleton's bones, a
    // sword in a hand — follows that joint. Kreate hangs nothing from a
    // bone, so it becomes a skin of one bone: every vertex wholly on it,
    // moved to where the bone's rest puts it so that the bone's pose brings
    // it back where the file has it. Left hanging from the armature, it
    // stood still while the bones walked off.
    for (index, node) in scene.nodes.iter().enumerate() {
        let (Some(Some(id)), ImportNodeData::Mesh(_)) = (made.get(index), node.data) else {
            continue;
        };
        if node.skin.is_some() {
            continue;
        }
        // The nearest joint above it, through any plain nodes between.
        let mut at = node.parent;
        let mut found = None;
        for _ in 0..=scene.nodes.len() {
            let Some(p) = at else { break };
            if let Some(rig) = rigs.iter().find(|r| r.joints.contains(&p)) {
                found = Some((rig, p));
                break;
            }
            at = scene.nodes[p].parent;
        }
        let Some((rig, joint)) = found else { continue };
        let Some(k) = rig.joints.iter().position(|j| *j == joint) else {
            continue;
        };
        let bone = rig.bone_of_joint[k];
        let (Some(posed), Some(rest), Some(world), Some(mesh_id)) = (
            doc.posed_bones(rig.object).get(bone).copied(),
            doc.armature_of(rig.object)
                .and_then(|(_, a)| a.bones.get(bone).map(|b| b.rest())),
            scene.world_transform(index),
            doc.object(*id).and_then(|o| o.mesh()),
        ) else {
            continue;
        };
        let Some(mut data) = doc.mesh(mesh_id).cloned() else {
            continue;
        };
        let into = rest * posed.inverse() * world;
        for p in data.positions_mut() {
            *p = into.transform_point3(p.as_dvec3()).as_vec3();
        }
        let n = data.num_verts() as usize;
        let name = rig.bone_names[k].clone();
        data.attributes_mut().insert(
            &kreate_scene::skin::weight_layer(&name),
            kreate_mesh::attribute::Domain::Point,
            kreate_mesh::attribute::AttrData::F32(std::sync::Arc::new(vec![1.0; n])),
        );
        // Its own copy: another object may wear the same mesh elsewhere.
        let mesh = doc.add_mesh(data);
        let rig_uid = doc.object(rig.object).map(|o| o.uid);
        let _ = doc.set_parent(*id, None);
        if let Some(object) = doc.object_mut(*id) {
            object.data = ObjectData::Mesh(mesh);
            object.transform = kreate_math::DTransform::IDENTITY;
            object.skin = rig_uid;
        }
        notes.retain(
            |n| !matches!(n, BuildNote::HungFromJoint { node: hung } if *hung == node.name),
        );
    }

    // The objects' shape keys: their mesh's targets, turned up as the node
    // says.
    for (index, node) in scene.nodes.iter().enumerate() {
        let (Some(Some(id)), ImportNodeData::Mesh(m)) = (made.get(index), node.data) else {
            continue;
        };
        let Some(targets) = scene.vertex_morphs.get(m).filter(|t| !t.is_empty()) else {
            continue;
        };
        let weights = scene.node_weights.get(index);
        if let Some(object) = doc.object_mut(*id) {
            object.shape_keys = targets
                .iter()
                .enumerate()
                .map(|(i, (name, _))| kreate_scene::shape::ShapeKey {
                    name: name.clone(),
                    value: weights.and_then(|w| w.get(i)).copied().unwrap_or(0.0),
                })
                .collect();
        }
    }

    build_animations(scene, &made, doc, &mut notes);
    build_shape_animations(scene, &made, doc);
    for rig in &rigs {
        build_bone_animation(scene, rig, doc);
    }

    let mut out: Vec<ObjectId> = made.into_iter().flatten().collect();
    out.extend(rigs.iter().map(|r| r.object));
    (out, notes)
}

/// Morph target weights moving, as shape-key curves on the object's action
/// — the one its movement went on, if it has one.
fn build_shape_animations(scene: &ImportScene, made: &[Option<ObjectId>], doc: &mut Document) {
    use crate::ir::ChannelInterpolation as I;
    use kreate_scene::animation::{shape_path, Action, Interpolation};
    let fps = if doc.playback.fps > 0.0 {
        doc.playback.fps
    } else {
        24.0
    };
    let start = doc.playback.start as f64;
    let mut last = f64::NEG_INFINITY;
    for channel in &scene.morph_channels {
        let (Some(Some(id)), Some(node)) = (made.get(channel.node), scene.nodes.get(channel.node))
        else {
            continue;
        };
        let ImportNodeData::Mesh(m) = node.data else {
            continue;
        };
        let Some(targets) = scene.vertex_morphs.get(m).filter(|t| !t.is_empty()) else {
            continue;
        };
        let per = targets.len();
        let stride = if channel.interpolation == I::CubicSpline {
            3 * per
        } else {
            per
        };
        let offset = if channel.interpolation == I::CubicSpline {
            per
        } else {
            0
        };
        let interpolation = if channel.interpolation == I::Step {
            Interpolation::Constant
        } else {
            Interpolation::Linear
        };
        let action_id = match doc.object(*id).and_then(|o| o.action) {
            Some(a) => a,
            None => {
                let mut action = Action::new(format!("{}Action", node.name));
                action.select_all_with(|_| false);
                let a = doc.add_action(action);
                if let Some(o) = doc.object_mut(*id) {
                    o.action = Some(a);
                }
                a
            }
        };
        let Some(action) = doc.action_mut(action_id) else {
            continue;
        };
        for (k, t) in channel.times.iter().enumerate() {
            let frame = start + *t as f64 * fps;
            last = last.max(frame);
            for (i, (name, _)) in targets.iter().enumerate() {
                if let Some(v) = channel.values.get(k * stride + offset + i) {
                    action
                        .curve_mut(&shape_path(name), 0)
                        .insert(frame, *v as f64, interpolation);
                }
            }
        }
        action.select_all_with(|_| false);
    }
    if last.is_finite() {
        if last.ceil() as i32 > doc.playback.end {
            doc.playback.end = last.ceil() as i32;
        }
        let frame = doc.playback.frame;
        doc.animate(frame);
    }
}

/// One skin, built as an armature.
struct Rig {
    skin: usize,
    object: ObjectId,
    /// Node indices, in the skin's joint order — a vertex's joint number.
    joints: Vec<usize>,
    /// The bone each joint became, in the same order.
    bone_names: Vec<String>,
    /// The bone each joint became, by index into the armature's bones.
    bone_of_joint: Vec<usize>,
    /// Where its skinned meshes stand: at the origin or at their node,
    /// whichever made the binds come apart cleanly, and at the size that
    /// makes their scale one.
    mesh_place: kreate_math::DAffine3,
    /// Each joint's scale at the bind, which a bone's frame cannot hold: a
    /// pose is the joint's placement with it taken out, so a joint scaled
    /// as it was bound poses at one and its children inherit nothing extra.
    bind_scale: Vec<kreate_math::DVec3>,
    /// What the skinned meshes' vertices are moved by first, in their own
    /// space: the uneven stretch the binds shared, taken out of them.
    mesh_warp: Option<kreate_math::DAffine3>,
    /// The turn from each joint's frame to its bone's: none where the
    /// joint's own axis runs to its child, and otherwise what stands the
    /// bone towards it. A pose is the joint's placement turned the same way,
    /// so what the bones do to the skin is unchanged.
    turn: Vec<kreate_math::DQuat>,
}

/// Every skin as an armature object at the world origin: a bone per joint,
/// its frame the joint's frame at the bind, so a joint's turn is the bone's.
fn build_armatures(scene: &ImportScene, doc: &mut Document) -> Vec<Rig> {
    use kreate_math::{DAffine3, DQuat, DVec3};
    use kreate_scene::armature::{Armature, Bone};
    let mut rigs = Vec::new();
    let mut claimed: std::collections::HashSet<usize> = std::collections::HashSet::new();
    for (s, skin) in scene.skins.iter().enumerate() {
        // A joint in two skins is a bone in the first.
        //
        // Every joint or none: a joint's position in the list is what the
        // inverse binds and every vertex's joint indices count by, so one
        // dropped from the middle would give each joint after it its
        // neighbour's bind and its neighbour's vertices.
        if skin.joints.iter().any(|j| *j >= scene.nodes.len()) {
            continue;
        }
        let joints: Vec<usize> = skin.joints.clone();
        if joints.is_empty() || joints.iter().any(|j| claimed.contains(j)) {
            continue;
        }
        claimed.extend(joints.iter().copied());
        // Where each joint stood at the bind, in Kreate's space. An inverse
        // bind matrix takes a vertex to its joint; where the mesh itself
        // stands is the one freedom left — at the origin, as glTF draws a
        // skin and Sketchfab's files expect, its node ignored; or where its
        // node puts it, which Kreate's own files fold into the matrices.
        // Either draws the same, provided each joint's bind comes apart into
        // a bone's turn and place and an even scale; so the one that comes
        // apart cleanly is taken, the origin when both do. When the file
        // has no matrices the joints' nodes are the bind.
        let mesh_world = scene
            .nodes
            .iter()
            .position(|n| n.skin == Some(s))
            .and_then(|n| scene.world_transform(n))
            .unwrap_or(DAffine3::IDENTITY);
        // A joint no vertex follows — a finger's tip, the top of the head —
        // has an identity for its matrix in some files. It says nothing of
        // the bind: it is left out of how the binds are read, and stood
        // where its node stands from its parent joint's, below.
        let mut followed = vec![false; joints.len()];
        for node in scene.nodes.iter().filter(|n| n.skin == Some(s)) {
            let crate::ir::ImportNodeData::Mesh(m) = node.data else {
                continue;
            };
            let Some(Some(vs)) = scene.vertex_skins.get(m) else {
                continue;
            };
            for (js, ws) in vs.joints.iter().zip(&vs.weights) {
                for (j, w) in js.iter().zip(ws) {
                    if *w > 0.0 {
                        if let Some(f) = followed.get_mut(*j as usize) {
                            *f = true;
                        }
                    }
                }
            }
        }
        let blank: Vec<bool> = (0..joints.len())
            .map(|k| {
                !followed[k]
                    && skin
                        .inverse_bind
                        .as_ref()
                        .and_then(|m| m.get(k))
                        .is_some_and(|m| m.abs_diff_eq(glam::Mat4::IDENTITY, 1e-6))
            })
            .collect();
        let blank = if blank.iter().all(|b| *b) {
            vec![false; joints.len()]
        } else {
            blank
        };
        let binds_at = |mesh: DAffine3| -> Vec<DAffine3> {
            joints
                .iter()
                .enumerate()
                .map(
                    |(k, node)| match skin.inverse_bind.as_ref().and_then(|m| m.get(k)) {
                        Some(m) => mesh * scene.matrix_to_kreate(m.inverse()),
                        None => scene.world_transform(*node).unwrap_or(DAffine3::IDENTITY),
                    },
                )
                .collect()
        };
        // How far a bind is from a turn, a place and an even scale.
        let untidy = |binds: &[DAffine3]| -> f64 {
            binds
                .iter()
                .zip(&blank)
                .filter(|(_, b)| !**b)
                .map(|(m, _)| {
                    let (scale, turn, place) = m.to_scale_rotation_translation();
                    let even = (scale.x + scale.y + scale.z) / 3.0;
                    let tidy =
                        DAffine3::from_scale_rotation_translation(DVec3::splat(even), turn, place);
                    let size = m.matrix3.x_axis.length().max(1e-9);
                    (m.matrix3.x_axis - tidy.matrix3.x_axis)
                        .length()
                        .max((m.matrix3.y_axis - tidy.matrix3.y_axis).length())
                        .max((m.matrix3.z_axis - tidy.matrix3.z_axis).length())
                        / size
                })
                .fold(0.0, f64::max)
        };
        // A mesh bound while stretched — every joint's bind the same uneven
        // scale on the outside — has that stretch taken out of the binds
        // and put into the mesh, where it is one linear map. Left in the
        // binds, each bone's own uneven scale met its parent's turn and made
        // a shear no pose can hold, and the body warped as it moved.
        let unwarp = |binds: Vec<DAffine3>| -> (Option<kreate_math::DMat3>, Vec<DAffine3>) {
            match common_stretch(&binds, &blank) {
                Some(n) => {
                    // Not a blank joint's: its identity was never stretched,
                    // and stretching it now would give it the uneven scale
                    // this is taking out.
                    let undo = DAffine3::from_mat3(n.inverse());
                    let binds = binds
                        .iter()
                        .zip(&blank)
                        .map(|(b, blank)| if *blank { *b } else { undo * *b })
                        .collect();
                    (Some(n), binds)
                }
                None => (None, binds),
            }
        };
        let (stretch_origin, at_origin) = unwarp(binds_at(DAffine3::IDENTITY));
        let (stretch_node, at_node) = unwarp(binds_at(mesh_world));
        let mesh_at_node = untidy(&at_node) + 1e-6 < untidy(&at_origin);
        let (chosen, bind, stretch) = if mesh_at_node {
            (mesh_world, at_node, stretch_node)
        } else {
            (DAffine3::IDENTITY, at_origin, stretch_origin)
        };
        // In the mesh's own space: the stretch, undone where the mesh stands.
        let mesh_warp =
            stretch.map(|n| chosen.inverse() * DAffine3::from_mat3(n.inverse()) * chosen);
        // And at the size of the joints themselves: a file whose matrices
        // are in centimetres under joints scaled to metres — Sketchfab's,
        // from Mixamo — otherwise stood its bones at rest forty times the
        // height of the body they move, and drew them so. The typical ratio
        // of a joint's scale in the file to its scale at the bind; an even
        // scale on the mesh is as free a choice as where it stands.
        let mut ratios: Vec<f64> = joints
            .iter()
            .zip(&bind)
            .zip(&blank)
            .filter(|(_, b)| !**b)
            .map(|(pair, _)| pair)
            .filter_map(|(node, b)| {
                let held = scene
                    .world_transform(*node)?
                    .to_scale_rotation_translation()
                    .0;
                let bound = b.to_scale_rotation_translation().0;
                let r = (held.element_sum() / 3.0) / (bound.element_sum() / 3.0);
                (r.is_finite() && r > 1e-12).then_some(r)
            })
            .collect();
        ratios.sort_by(f64::total_cmp);
        let typical = ratios.get(ratios.len() / 2).copied().unwrap_or(1.0);
        let resize = if (0.98..=1.02).contains(&typical) {
            DAffine3::IDENTITY
        } else {
            DAffine3::from_scale(DVec3::splat(typical))
        };
        let mesh_place = resize * chosen;
        let mut bind: Vec<DAffine3> = bind.iter().map(|m| resize * *m).collect();
        // The blank joints, stood where their nodes stand from their parent
        // joints' binds, parents first.
        {
            let blank = |k: usize| blank[k];
            let joint_parent = |k: usize| -> Option<usize> {
                let mut at = scene.nodes[joints[k]].parent;
                for _ in 0..=scene.nodes.len() {
                    let p = at?;
                    if let Some(pk) = joints.iter().position(|j| *j == p) {
                        return Some(pk);
                    }
                    at = scene.nodes.get(p)?.parent;
                }
                None
            };
            let mut fixed = vec![false; joints.len()];
            for _ in 0..joints.len() {
                let mut progress = false;
                for k in 0..joints.len() {
                    if fixed[k] || !blank(k) {
                        continue;
                    }
                    let Some(p) = joint_parent(k) else { continue };
                    if blank(p) && !fixed[p] {
                        continue;
                    }
                    let (Some(from), Some(to)) = (
                        scene.world_transform(joints[p]),
                        scene.world_transform(joints[k]),
                    ) else {
                        continue;
                    };
                    bind[k] = bind[p] * from.inverse() * to;
                    fixed[k] = true;
                    progress = true;
                }
                if !progress {
                    break;
                }
            }
        }
        // A bone's frame has no scale.
        let frames: Vec<(DQuat, DVec3)> = bind
            .iter()
            .map(|m| {
                let (_, r, t) = m.to_scale_rotation_translation();
                (r.normalize(), t)
            })
            .collect();
        // The nearest ancestor that is a joint of this skin.
        let parent_joint = |k: usize| -> Option<usize> {
            let mut at = scene.nodes[joints[k]].parent;
            for _ in 0..=scene.nodes.len() {
                let p = at?;
                if let Some(pk) = joints.iter().position(|j| *j == p) {
                    return Some(pk);
                }
                at = scene.nodes.get(p)?.parent;
            }
            None
        };
        let parents: Vec<Option<usize>> = (0..joints.len()).map(parent_joint).collect();
        // Parents first: by depth among the joints.
        let depth = |mut k: usize| {
            let mut d = 0;
            while let Some(p) = parents[k] {
                d += 1;
                k = p;
                if d > joints.len() {
                    break;
                }
            }
            d
        };
        let mut order: Vec<usize> = (0..joints.len()).collect();
        order.sort_by_key(|k| depth(*k));
        let mut armature = Armature::new(skin.name.clone());
        armature.bones.clear();
        let mut bone_of_joint = vec![0usize; joints.len()];
        let mut lengths = vec![0.0f64; joints.len()];
        let mut turns = vec![DQuat::IDENTITY; joints.len()];
        // Which way each bone points, in the world, once settled.
        let mut directions = vec![DVec3::ZERO; joints.len()];
        let children = |k: usize| -> Vec<usize> {
            (0..joints.len())
                .filter(|c| parents[*c] == Some(k))
                .collect()
        };
        let descendants = |k: usize| -> usize {
            (0..joints.len())
                .filter(|c| {
                    let mut at = parents[*c];
                    for _ in 0..joints.len() {
                        match at {
                            Some(p) if p == k => return true,
                            Some(p) => at = parents[p],
                            None => return false,
                        }
                    }
                    false
                })
                .count()
        };
        for &k in &order {
            let (joint_rotation, head) = frames[k];
            let own = joint_rotation * DVec3::Y;
            let kids = children(k);
            // A joint whose own axis runs to a child is a bone already, as
            // Blender's and Mixamo's are. One whose axes say nothing of
            // where its children are — Sketchfab's, converted from FBX with
            // the turns baked in — is stood towards them: the middle of its
            // children, or, where they surround it as a hip's legs and spine
            // do, the one most of the skeleton hangs from. A tip carries on
            // the way its parent went.
            let follows = kids.iter().any(|c| {
                let to = frames[*c].1 - head;
                to.length() > 1e-9 && to.normalize().dot(own) > 0.9
            });
            let target: Option<DVec3> = if follows || kids.is_empty() {
                None
            } else {
                let middle = kids.iter().map(|c| frames[*c].1).sum::<DVec3>() / kids.len() as f64;
                let spread = kids
                    .iter()
                    .map(|c| (frames[*c].1 - head).length())
                    .sum::<f64>()
                    / kids.len() as f64;
                if (middle - head).length() > 0.25 * spread {
                    Some(middle)
                } else {
                    kids.iter()
                        .copied()
                        .max_by_key(|c| descendants(*c))
                        .map(|c| frames[c].1)
                }
            };
            let tip_way = parents[k]
                .filter(|p| kids.is_empty() && turns[*p] != DQuat::IDENTITY)
                .map(|p| directions[p]);
            let way = match (target, tip_way) {
                (Some(t), _) if (t - head).length() > 1e-9 => Some((t - head).normalize()),
                (None, Some(d)) => Some(d),
                _ => None,
            };
            if let Some(way) = way {
                let local = joint_rotation.inverse() * way;
                turns[k] = if local.dot(DVec3::Y) < -1.0 + 1e-9 {
                    DQuat::from_rotation_z(std::f64::consts::PI)
                } else {
                    DQuat::from_rotation_arc(DVec3::Y, local)
                };
            }
            let rotation = joint_rotation * turns[k];
            let along = rotation * DVec3::Y;
            directions[k] = along;
            // As long as the farthest child joint lies along it; otherwise
            // its parent's length, or a tenth of a unit.
            let reach = kids
                .iter()
                .map(|c| (frames[*c].1 - head).dot(along))
                .fold(0.0f64, f64::max);
            let length = if reach > 1e-4 {
                reach
            } else {
                parents[k]
                    .map(|p| lengths[p])
                    .filter(|l| *l > 0.0)
                    .unwrap_or(0.1)
            };
            lengths[k] = length;
            // The roll that turns the shortest-arc frame onto the joint's.
            let align = if along.dot(DVec3::Y) < -1.0 + 1e-12 {
                DQuat::from_rotation_z(std::f64::consts::PI)
            } else {
                DQuat::from_rotation_arc(DVec3::Y, along)
            };
            let twist = align.inverse() * rotation;
            let roll = 2.0 * twist.y.atan2(twist.w);
            let name = armature.unique_name(&scene.nodes[joints[k]].name);
            bone_of_joint[k] = armature.add_bone(Bone {
                name,
                parent: parents[k].map(|p| bone_of_joint[p]),
                head,
                tail: head + along * length,
                roll,
                ..Default::default()
            });
        }
        let bone_names: Vec<String> = bone_of_joint
            .iter()
            .map(|b| armature.bones[*b].name.clone())
            .collect();
        let name = if skin.name.is_empty() {
            "Armature".to_string()
        } else {
            skin.name.clone()
        };
        let id = doc.add_armature(armature);
        let object = doc.add_object(Object::new(name, ObjectData::Armature(id)));
        let rig = Rig {
            skin: s,
            object,
            joints,
            bone_names,
            bone_of_joint,
            mesh_place,
            bind_scale: bind
                .iter()
                .map(|m| m.to_scale_rotation_translation().0)
                .collect(),
            turn: turns,
            mesh_warp,
        };
        // Standing as the file's nodes stand, which need not be the bind.
        let pose = rig_pose(scene, &rig, doc, None);
        if let Some(o) = doc.object_mut(object) {
            for (name, t) in pose {
                if !t.to_affine().abs_diff_eq(DAffine3::IDENTITY, 1e-6) {
                    o.pose.entry(&name).transform = t;
                }
            }
        }
        rigs.push(rig);
    }
    rigs
}

/// The uneven stretch every bind shares on its outside, when they do: each
/// bind's linear part `L = N · J`, `J` a turn and an even scale, so `L Lᵀ`
/// is `N Nᵀ` but for each joint's own scale. `N` is that's square root,
/// even in size. `None` when there is none, or when the binds disagree.
fn common_stretch(binds: &[kreate_math::DAffine3], skip: &[bool]) -> Option<kreate_math::DMat3> {
    use kreate_math::DMat3;
    let shapes: Vec<DMat3> = binds
        .iter()
        .zip(skip.iter().chain(std::iter::repeat(&false)))
        .filter(|(_, s)| !**s)
        .map(|(b, _)| {
            let l = b.matrix3;
            let g = l * l.transpose();
            let trace = g.x_axis.x + g.y_axis.y + g.z_axis.z;
            g * (3.0 / trace)
        })
        .filter(|g| g.is_finite())
        .collect();
    let first = *shapes.first()?;
    let apart = |a: &DMat3, b: &DMat3| {
        (*a - *b)
            .to_cols_array()
            .iter()
            .fold(0.0f64, |m, x| m.max(x.abs()))
    };
    if shapes.iter().any(|g| apart(g, &first) > 1e-4) || apart(&first, &DMat3::IDENTITY) < 1e-4 {
        return None;
    }
    // The square root of a symmetric positive matrix, by Denman and Beavers.
    let (mut y, mut z) = (first, DMat3::IDENTITY);
    for _ in 0..30 {
        let (yi, zi) = (y.inverse(), z.inverse());
        y = (y + zi) * 0.5;
        z = (z + yi) * 0.5;
    }
    let n = y * y.determinant().cbrt().recip();
    n.is_finite().then_some(n)
}

/// Each bone's pose that puts it where its joint is at time `t` (seconds)
/// of the clip numbered `.0`, or as the nodes stand when `None`.
///
/// One clip at a time: a file's takes — idle, walk, run — each key the same
/// joints over their own seconds, and read together the last one listed
/// overwrote the rest.
fn rig_pose(
    scene: &ImportScene,
    rig: &Rig,
    doc: &Document,
    at: Option<(usize, f32)>,
) -> Vec<(String, kreate_math::DTransform)> {
    use kreate_math::DAffine3;
    let Some((_, armature)) = doc.armature_of(rig.object) else {
        return Vec::new();
    };
    // A node's placement under its parent at `t`.
    let local = |node: usize| -> DAffine3 {
        let n = &scene.nodes[node];
        let mut placed = n.transform;
        if let Some((clip, t)) = at {
            if let Some(animation) = scene.animations.get(clip) {
                for c in animation
                    .channels
                    .iter()
                    .filter(|c| c.node == node && c.key_count() > 0)
                {
                    match c.values {
                        crate::ir::ChannelValues::Translation(_) => {
                            placed.translation = c.vec3_at(t).unwrap_or(placed.translation)
                        }
                        crate::ir::ChannelValues::Rotation(_) => {
                            placed.rotation = c.quat_at(t).unwrap_or(placed.rotation)
                        }
                        crate::ir::ChannelValues::Scale(_) => {
                            placed.scale = c.vec3_at(t).unwrap_or(placed.scale)
                        }
                    }
                }
            }
        }
        scene.place(node, &placed)
    };
    let world = |node: usize| -> DAffine3 {
        let mut out = DAffine3::IDENTITY;
        let mut at = Some(node);
        for _ in 0..=scene.nodes.len() {
            let Some(n) = at else { break };
            out = local(n) * out;
            at = scene.nodes[n].parent;
        }
        out
    };
    // Bones are parents first, so each parent's posed frame is ready.
    let mut posed: Vec<DAffine3> = vec![DAffine3::IDENTITY; armature.bones.len()];
    let mut joint_of_bone = vec![usize::MAX; armature.bones.len()];
    for (k, b) in rig.bone_of_joint.iter().enumerate() {
        joint_of_bone[*b] = k;
    }
    let mut out = Vec::new();
    for (i, bone) in armature.bones.iter().enumerate() {
        let Some(&k) = joint_of_bone.get(i).filter(|k| **k != usize::MAX) else {
            continue;
        };
        let held = rig
            .bind_scale
            .get(k)
            .copied()
            .filter(|s| s.min_element() > 1e-9)
            .unwrap_or(kreate_math::DVec3::ONE);
        let turn = rig
            .turn
            .get(k)
            .copied()
            .unwrap_or(kreate_math::DQuat::IDENTITY);
        let at =
            world(rig.joints[k]) * DAffine3::from_scale(held.recip()) * DAffine3::from_quat(turn);
        let base = match bone.parent {
            Some(p) => posed[p] * armature.bones[p].rest().inverse() * bone.rest(),
            None => bone.rest(),
        };
        let pose = kreate_math::DTransform::from_affine(base.inverse() * at);
        posed[i] = base * pose.to_affine();
        out.push((bone.name.clone(), pose));
    }
    out
}

/// The most whole frames a clip is sampled at, over an hour of film. A file
/// with one key a year in would otherwise be sampled until memory ran out;
/// past this the samples are spread over the same range.
const MOST_FRAMES: f64 = 100_000.0;

/// The whole frames between two, neither of them included.
fn whole_frames(first: f64, last: f64) -> impl Iterator<Item = f64> {
    let from = first.floor() + 1.0;
    let count = (last - from).ceil().max(0.0);
    let step = (count / MOST_FRAMES).ceil().max(1.0);
    (0..(count / step).ceil() as u64)
        .map(move |k| from + k as f64 * step)
        .filter(move |f| *f < last)
}

/// Adds a key to `curve`: at its end when it is after every other, without
/// looking through them all for one it replaces, which over a long clip is
/// most of the time an import takes.
fn add_key(
    curve: &mut kreate_scene::animation::FCurve,
    frame: f64,
    value: f64,
    interpolation: kreate_scene::animation::Interpolation,
) {
    use kreate_scene::animation::{Keyframe, SAME_FRAME};
    match curve.keys.last() {
        Some(last) if frame - last.frame >= SAME_FRAME => curve.keys.push(Keyframe {
            selected: true,
            ..Keyframe::new(frame, value, interpolation)
        }),
        _ => curve.insert(frame, value, interpolation),
    }
}

/// `first`, every whole frame after it, and `last`.
fn every_frame(first: f64, last: f64) -> Vec<f64> {
    let mut frames = vec![first];
    frames.extend(whole_frames(first, last));
    if last > first {
        frames.push(last);
    }
    frames
}

/// The clips' movement of a skin's joints, as its armature's actions: every
/// frame of each clip's range, each bone's pose keyed.
///
/// The first clip that moves the rig is what it plays; every later one is a
/// muted NLA strip beside it — the file's other takes, kept to be switched
/// on, as an object's later clips are.
fn build_bone_animation(scene: &ImportScene, rig: &Rig, doc: &mut Document) {
    use kreate_scene::animation::{bone_path, Action, Interpolation};
    let fps = if doc.playback.fps > 0.0 {
        doc.playback.fps
    } else {
        24.0
    };
    let start = doc.playback.start as f64;
    let frame_of = |t: f32| start + t as f64 * fps;
    let name = doc
        .object(rig.object)
        .map(|o| o.name.clone())
        .unwrap_or_default();
    let mut playing = false;
    let mut last_frame = f64::NEG_INFINITY;
    for (clip, animation) in scene.animations.iter().enumerate() {
        let times: Vec<f32> = animation
            .channels
            .iter()
            .filter(|c| rig.joints.contains(&c.node))
            .flat_map(|c| c.times[..c.key_count()].iter().copied())
            .collect();
        let (Some(first), Some(last)) = (
            times.iter().copied().reduce(f32::min),
            times.iter().copied().reduce(f32::max),
        ) else {
            continue;
        };
        // Every clip from the scene's start, as the file's seconds are
        // from its own: a strip switched on plays where it was made to.
        let (a, b) = (frame_of(first), frame_of(last));
        let frames = every_frame(a, b);
        let mut action = Action::new(if scene.animations.len() > 1 {
            format!("{name}|{}", animation.name)
        } else {
            format!("{name}Action")
        });
        let mut previous: std::collections::HashMap<String, kreate_math::DQuat> =
            std::collections::HashMap::new();
        for frame in &frames {
            let t = ((frame - start) / fps) as f32;
            for (bone, pose) in rig_pose(scene, rig, doc, Some((clip, t))) {
                for i in 0..3u8 {
                    add_key(
                        action.curve_mut(&bone_path(&bone, "location"), i),
                        *frame,
                        pose.translation[i as usize],
                        Interpolation::Linear,
                    );
                    add_key(
                        action.curve_mut(&bone_path(&bone, "scale"), i),
                        *frame,
                        pose.scale[i as usize],
                        Interpolation::Linear,
                    );
                }
                // On the previous key's side: q and -q are one turn, and the
                // curves draw straight lines between numbers.
                let mut q = pose.rotation;
                if previous.get(&bone).is_some_and(|p| p.dot(q) < 0.0) {
                    q = -q;
                }
                previous.insert(bone.clone(), q);
                for (i, v) in [q.w, q.x, q.y, q.z].into_iter().enumerate() {
                    add_key(
                        action.curve_mut(&bone_path(&bone, "rotation_quaternion"), i as u8),
                        *frame,
                        v,
                        Interpolation::Linear,
                    );
                }
            }
        }
        action.select_all_with(|_| false);
        let label = action.name.clone();
        let id = doc.add_action(action);
        let Some(o) = doc.object_mut(rig.object) else {
            return;
        };
        if playing {
            let range = (a, b.max(a));
            let mut strip = kreate_scene::nla::NlaStrip::new(label, id, range.0, range);
            strip.mute = true;
            o.nla.push(strip);
        } else {
            o.action = Some(id);
            playing = true;
            last_frame = b;
        }
    }
    // The range grows to hold the clip that plays; the muted ones are the
    // user's to switch on.
    if last_frame.is_finite() && last_frame.ceil() as i32 > doc.playback.end {
        doc.playback.end = last_frame.ceil() as i32;
    }
    if playing {
        let frame = doc.playback.frame;
        doc.animate(frame);
    }
}

/// The file's clips as actions: one per animated node, keyed on the frames
/// the file keyed.
///
/// glTF keys a node's whole placement, in its own axes, with a quaternion; the
/// document keys location, Euler angles and scale on Z-up. So every key is the
/// whole placement at that instant, put through the same conversion the rest
/// placement went through — asking the channels where the node is rather than
/// converting their numbers one by one, which the axis change would scramble.
///
/// Where the file's curve is not one the document can draw between keys —
/// a cubic spline, or a rotation (a slerp is not a straight line in Euler
/// angles) — it is sampled every frame. Straight lines and holds are exact on
/// the file's own keys.
fn build_animations(
    scene: &ImportScene,
    made: &[Option<ObjectId>],
    doc: &mut Document,
    notes: &mut Vec<BuildNote>,
) {
    use crate::ir::ChannelInterpolation as I;
    use kreate_scene::animation::{Action, Interpolation};
    let fps = if doc.playback.fps > 0.0 {
        doc.playback.fps
    } else {
        24.0
    };
    let start = doc.playback.start as f64;
    let mut animated: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut last_frame = f64::NEG_INFINITY;
    for animation in &scene.animations {
        let mut nodes: Vec<usize> = animation.channels.iter().map(|c| c.node).collect();
        nodes.sort_unstable();
        nodes.dedup();
        for node in nodes {
            let (Some(Some(object)), Some(rest)) = (made.get(node), scene.nodes.get(node)) else {
                continue;
            };
            // A later clip on a node that already has one becomes a muted
            // NLA strip: an object plays one action, and the others are
            // still the file's takes, there to be switched on.
            let later = !animated.insert(node);
            if later {
                notes.push(BuildNote::LaterClip {
                    animation: animation.name.clone(),
                    node: rest.name.clone(),
                });
            }
            let channels: Vec<_> = animation
                .channels
                .iter()
                .filter(|c| c.node == node && c.key_count() > 0)
                .collect();
            if channels.is_empty() {
                continue;
            }
            let mut times: Vec<f32> = channels
                .iter()
                .flat_map(|c| c.times[..c.key_count()].iter().copied())
                .collect();
            times.sort_by(f32::total_cmp);
            times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            let step = channels.iter().all(|c| c.interpolation == I::Step);
            let sampled = channels.iter().any(|c| {
                c.interpolation == I::CubicSpline
                    || (c.interpolation == I::Linear
                        && matches!(c.values, crate::ir::ChannelValues::Rotation(_))
                        && c.key_count() > 1)
            });
            let frame_of = |t: f32| start + t as f64 * fps;
            let mut frames: Vec<f64> = times.iter().map(|t| frame_of(*t)).collect();
            if sampled {
                let (first, last) = (frames[0], frames[frames.len() - 1]);
                frames.extend(whole_frames(first, last));
                frames.sort_by(f64::total_cmp);
                frames.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            }
            let (mut moves_t, mut moves_r, mut moves_s) = (false, false, false);
            for c in &channels {
                match c.values {
                    crate::ir::ChannelValues::Translation(_) => moves_t = true,
                    crate::ir::ChannelValues::Rotation(_) => moves_r = true,
                    crate::ir::ChannelValues::Scale(_) => moves_s = true,
                }
            }
            let interpolation = if step {
                Interpolation::Constant
            } else {
                Interpolation::Linear
            };
            let mut action = Action::new(format!("{}Action", rest.name));
            let mut previous_euler: Option<kreate_math::DVec3> = None;
            for frame in &frames {
                let t = ((frame - start) / fps) as f32;
                let mut placed = rest.transform;
                for c in &channels {
                    match c.values {
                        crate::ir::ChannelValues::Translation(_) => {
                            placed.translation = c.vec3_at(t).unwrap_or(placed.translation)
                        }
                        crate::ir::ChannelValues::Rotation(_) => {
                            placed.rotation = c.quat_at(t).unwrap_or(placed.rotation)
                        }
                        crate::ir::ChannelValues::Scale(_) => {
                            placed.scale = c.vec3_at(t).unwrap_or(placed.scale)
                        }
                    }
                }
                let local = to_transform(scene.place(node, &placed));
                if moves_t {
                    for i in 0..3u8 {
                        add_key(
                            action.curve_mut("location", i),
                            *frame,
                            local.translation[i as usize],
                            interpolation,
                        );
                    }
                }
                if moves_r {
                    let euler = continuous_euler(local.rotation, previous_euler);
                    previous_euler = Some(euler);
                    for i in 0..3u8 {
                        add_key(
                            action.curve_mut("rotation_euler", i),
                            *frame,
                            euler[i as usize],
                            interpolation,
                        );
                    }
                }
                if moves_s {
                    for i in 0..3u8 {
                        add_key(
                            action.curve_mut("scale", i),
                            *frame,
                            local.scale[i as usize],
                            interpolation,
                        );
                    }
                }
                last_frame = last_frame.max(*frame);
            }
            action.select_all_with(|_| false);
            let name = action.name.clone();
            let id = doc.add_action(action);
            if let Some(o) = doc.object_mut(*object) {
                if later {
                    let range = (frames[0], frames[frames.len() - 1]);
                    let mut strip = kreate_scene::nla::NlaStrip::new(name, id, range.0, range);
                    strip.mute = true;
                    o.nla.push(strip);
                } else {
                    o.action = Some(id);
                }
            }
        }
    }
    // The scene's range grows to hold what arrived, and never shrinks: a clip
    // that ends past frame 250 should play to its end, and one shorter than
    // the range leaves the author's range alone.
    if last_frame.is_finite() && last_frame.ceil() as i32 > doc.playback.end {
        doc.playback.end = last_frame.ceil() as i32;
    }
    if !animated.is_empty() {
        let frame = doc.playback.frame;
        doc.animate(frame);
    }
}

/// Euler angles for `q`, chosen to be nearest the previous key's: a spin past
/// half a turn would otherwise jump back by a whole one between two keys, and
/// the curve would play the long way round.
pub(crate) fn continuous_euler(
    q: kreate_math::DQuat,
    previous: Option<kreate_math::DVec3>,
) -> kreate_math::DVec3 {
    kreate_scene::animation::nearest_euler(q, previous.unwrap_or_default())
}

/// The file's materials as datablocks, in the file's order, with their images.
///
/// An image becomes one datablock per *space* it is used in: glTF lets one
/// picture be both a base colour and a roughness map, and the document
/// declares a space per image (§2.1), so the two uses are two datablocks. The
/// usual case — each image in one slot — is one each.
fn build_materials(
    scene: &ImportScene,
    doc: &mut Document,
    notes: &mut Vec<BuildNote>,
) -> Vec<MaterialId> {
    let mut made: std::collections::HashMap<(usize, ColorSpace), ImageId> =
        std::collections::HashMap::new();
    scene
        .materials
        .iter()
        .map(|m| {
            let mut image_for = |index: Option<usize>, space: ColorSpace| -> Option<ImageId> {
                let index = index?;
                if let Some(id) = made.get(&(index, space)) {
                    return Some(*id);
                }
                let built = scene.images.get(index).and_then(|image| {
                    if image.pixels.is_empty() {
                        return None;
                    }
                    crate::image_import::image_from_rgba8(
                        &image.name,
                        image.width,
                        image.height,
                        &image.pixels,
                        space,
                    )
                    .ok()
                });
                match built {
                    Some(image) => {
                        let id = doc.add_image(image);
                        made.insert((index, space), id);
                        Some(id)
                    }
                    None => {
                        notes.push(BuildNote::MissingImage {
                            material: m.name.clone(),
                        });
                        None
                    }
                }
            };
            let base_color_image =
                image_for(m.base_color_texture, MaterialMap::BaseColor.color_space());
            let metallic_roughness_image = image_for(
                m.metallic_roughness_texture,
                MaterialMap::MetallicRoughness.color_space(),
            );
            let normal_image = image_for(m.normal_texture, MaterialMap::Normal.color_space());
            let emission_image = image_for(m.emissive_texture, MaterialMap::Emission.color_space());
            // The same picture as the metal-roughness one when the file packed
            // them — glTF's ORM maps — so one image, not two copies of it.
            let occlusion_image = if m.occlusion_texture.is_some()
                && m.occlusion_texture == m.metallic_roughness_texture
            {
                metallic_roughness_image
            } else {
                image_for(m.occlusion_texture, MaterialMap::Occlusion.color_space())
            };
            doc.add_material(kreate_scene::Material {
                name: m.name.clone(),
                // Linear on both sides — glTF's factor is linear, and so is the
                // datablock's colour — so this is a copy, not a decode.
                base_color: kreate_math::SceneRgb::new(
                    m.base_color[0],
                    m.base_color[1],
                    m.base_color[2],
                ),
                alpha: m.base_color[3],
                metallic: m.metallic,
                roughness: m.roughness,
                base_color_image,
                metallic_roughness_image,
                normal_image,
                emission_image,
                occlusion_image,
                occlusion_strength: m.occlusion_strength.clamp(0.0, 1.0),
                normal_strength: m.normal_scale,
                // The glow's colour and how bright, kept apart as the
                // datablock keeps them; a file with a colour and no strength
                // means it as written.
                emission: kreate_math::SceneRgb::new(m.emissive.x, m.emissive.y, m.emissive.z),
                emission_strength: if m.emissive == glam::Vec3::ZERO {
                    0.0
                } else {
                    m.emissive_strength
                },
                transmission: m.transmission,
                ior: m.ior,
                alpha_clip: m.alpha_clip,
                double_sided: m.double_sided,
                layers: m.layers,
                ..Default::default()
            })
        })
        .collect()
}

/// A transform in the shape the document stores.
fn to_transform(affine: kreate_math::DAffine3) -> kreate_math::DTransform {
    kreate_math::DTransform::from_affine(affine)
}

/// The picture each of the three channels of a packed one is from, and which
/// channel of it: the last two are roughness and metal.
type Packed = [Option<(ImageId, usize)>; 3];

/// Roughness and metal that come from pictures of their own, or from other
/// channels than the formats have them in, and what each is multiplied by,
/// metal first. `None` where they do not, or where something else feeds one.
fn packed_of(
    graph: &kreate_scene::shader::ShaderGraph,
    beyond: &[usize],
) -> Option<(Packed, (f32, f32))> {
    use kreate_scene::shader::NodeKind;
    if !beyond.iter().any(|s| matches!(s, 1 | 2)) {
        return None;
    }
    let surface = graph.output()?;
    let NodeKind::Surface {
        metallic,
        roughness,
        ..
    } = graph.nodes[surface].kind
    else {
        return None;
    };
    let part = |socket: usize, own: f32| match graph.incoming(surface, socket) {
        None => Some((None, own)),
        Some(_) => {
            let from = graph.plain_input(socket)?;
            Some((from.image.zip(from.channel), from.by.r))
        }
    };
    let (metal, rough) = (part(1, metallic)?, part(2, roughness)?);
    Some(([None, rough.0, metal.0], (metal.1, rough.1)))
}

/// Turns a document into a scene an exporter can write.
///
/// The inverse of [`build_into`], and the half that did not exist: an export
/// took a list of `(name, &MeshData)` pairs, so a lit scene could arrive and
/// could not leave. §5.7's fidelity contract only held in one direction, which
/// is not a contract — a round trip either closes or it is a one-way door with
/// a hopeful name.
///
/// Notes are [`LossyNote`]s rather than [`BuildNote`]s because this is the
/// export direction and they are what an exporter already returns: a caller
/// writing a file gets one list to show, not two.
pub fn scene_from_document(doc: &Document) -> (ExportScene<'_>, Vec<LossyNote>) {
    let mut notes = Vec::new();

    // The material table, and where each id landed in it. Every material, not
    // only the used ones: a document's material list is authored data and a
    // slot pointing at one nothing happens to use today is still the author's.
    let mut material_index: std::collections::HashMap<MaterialId, usize> =
        std::collections::HashMap::new();
    let mut materials = Vec::new();
    // Each image once, however many materials and slots use it, so a file
    // carries one copy of a shared texture — the sharing the document had.
    let images = std::cell::RefCell::new(Vec::<ImportImage>::new());
    let mut image_index: std::collections::HashMap<ImageId, usize> =
        std::collections::HashMap::new();
    let mut texture = |map: MaterialMap, id: Option<ImageId>, notes: &mut Vec<LossyNote>| {
        let id = id?;
        if let Some(index) = image_index.get(&id) {
            return Some(*index);
        }
        let image = doc.image(id)?;
        if image.format == kreate_scene::PixelFormat::Rgba16F {
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "{}: a float image was written as eight bits, and lost its range above one",
                    image.name
                ),
            });
        }
        let mut images = images.borrow_mut();
        let index = images.len();
        images.push(ImportImage {
            name: image.name.clone(),
            width: image.width(),
            height: image.height(),
            pixels: crate::image_import::rgba8_of(image, map.color_space()),
        });
        image_index.insert(id, index);
        Some(index)
    };
    // Roughness and metal out of a node graph, in one picture.
    let mut packed_index: std::collections::HashMap<Packed, usize> =
        std::collections::HashMap::new();
    for (id, material) in doc.materials() {
        // What a material without nodes can say, which is all these formats
        // have: of one with nodes, the numbers and the pictures that go into
        // its surface plainly.
        let kreate_scene::document::Flat {
            material: flat,
            mut beyond,
        } = material.flat();
        let (mut metallic, mut roughness) = (flat.metallic, flat.roughness);
        let mut numbers = texture(
            MaterialMap::MetallicRoughness,
            flat.metallic_roughness_image,
            &mut notes,
        );
        let apart = material.graph.as_ref().and_then(|g| packed_of(g, &beyond));
        if let Some((parts, by)) = apart {
            use crate::image_import::Reading;
            let index = match packed_index.get(&parts) {
                Some(index) => Some(*index),
                None => {
                    let read = parts.map(|part| {
                        let (image, channel) = part?;
                        Some((doc.image(image)?, Reading::Channel(channel)))
                    });
                    let name = read.iter().flatten().next().map(|(i, _)| i.name.clone());
                    crate::image_import::packed(read).map(|(width, height, pixels)| {
                        images.borrow_mut().push(ImportImage {
                            name: name.unwrap_or_default(),
                            width,
                            height,
                            pixels,
                        });
                        let index = images.borrow().len() - 1;
                        packed_index.insert(parts, index);
                        index
                    })
                }
            };
            if index.is_some() {
                numbers = index;
                (metallic, roughness) = by;
                beyond.retain(|s| !matches!(s, 1 | 2));
            }
        }
        if !beyond.is_empty() {
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "{}: its nodes draw more than the file can hold; its plain colour, numbers and pictures were written",
                    material.name
                ),
            });
        }
        material_index.insert(id, materials.len());
        materials.push(ImportMaterial {
            name: flat.name.clone(),
            base_color: [
                flat.base_color.r,
                flat.base_color.g,
                flat.base_color.b,
                flat.alpha,
            ],
            metallic,
            roughness,
            // The glow: its colour, and how bright as the extension's
            // multiplier — the datablock's strength, unchanged, so it comes
            // back the same number.
            emissive: if flat.emission_strength > 0.0 {
                glam::Vec3::new(flat.emission.r, flat.emission.g, flat.emission.b)
            } else {
                glam::Vec3::ZERO
            },
            base_color_texture: texture(MaterialMap::BaseColor, flat.base_color_image, &mut notes),
            metallic_roughness_texture: numbers,
            normal_texture: texture(MaterialMap::Normal, flat.normal_image, &mut notes),
            emissive_texture: texture(MaterialMap::Emission, flat.emission_image, &mut notes),
            occlusion_texture: texture(MaterialMap::Occlusion, flat.occlusion_image, &mut notes),
            occlusion_strength: flat.occlusion_strength,
            normal_scale: flat.normal_strength,
            emissive_strength: if flat.emission_strength > 0.0 {
                flat.emission_strength
            } else {
                1.0
            },
            transmission: flat.transmission,
            ior: flat.ior,
            alpha_clip: flat.alpha_clip,
            double_sided: flat.double_sided,
            layers: flat.layers,
        });
    }
    let images = images.into_inner();

    let mut meshes: Vec<(String, &kreate_mesh::MeshData)> = Vec::new();
    let mut mesh_slots: Vec<Vec<Option<usize>>> = Vec::new();
    let mut mesh_index = std::collections::HashMap::new();
    let mut lights = Vec::new();
    let mut light_index = std::collections::HashMap::new();
    let mut cameras = Vec::new();
    let mut camera_index = std::collections::HashMap::new();
    let mut nodes: Vec<ExportNode> = Vec::new();
    let mut node_of = std::collections::HashMap::new();
    let mut morph_targets: Vec<Vec<String>> = Vec::new();

    for (id, object) in doc.objects() {
        node_of.insert(id, nodes.len());
        let data = match object.data {
            // A mesh id the document no longer has. Resolved here rather than
            // when the list is handed over, because dropping an entry later
            // would shift every index after it and hang the wrong geometry on
            // every node that followed.
            ObjectData::Mesh(mesh) => match doc.mesh(mesh) {
                None => {
                    notes.push(LossyNote::Unsupported {
                        what: format!("{}: its mesh is not in the document", object.name),
                    });
                    ImportNodeData::Empty
                }
                // Deduplicated on the id, which is what a linked duplicate is:
                // two objects and one mesh. glTF says the same thing the same
                // way — several nodes pointing at one mesh — so the sharing
                // survives the file rather than becoming two copies.
                Some(data) => {
                    let index = *mesh_index.entry(mesh).or_insert_with(|| {
                        // The shape keys the first object using it names, in
                        // its order, that the mesh has offsets for.
                        morph_targets.push(
                            object
                                .shape_keys
                                .iter()
                                .filter(|k| {
                                    data.attributes()
                                        .get_f32x3(&kreate_scene::shape::layer(&k.name))
                                        .is_some()
                                })
                                .map(|k| k.name.clone())
                                .collect(),
                        );
                        let mut slots: Vec<Option<usize>> = doc
                            .mesh_slots(mesh)
                            .iter()
                            .map(|slot| slot.and_then(|id| material_index.get(&id).copied()))
                            .collect();
                        // One slot with nothing in it: with no slots at all a
                        // face's number is taken for the material's, and a
                        // plain desk was written in the scene's first one.
                        if slots.is_empty() {
                            slots.push(None);
                        }
                        mesh_slots.push(slots);
                        meshes.push((object.name.clone(), data));
                        meshes.len() - 1
                    });
                    ImportNodeData::Mesh(index)
                }
            },
            ObjectData::Light(light) => {
                let index = *light_index.entry(light).or_insert_with(|| {
                    lights.push(match doc.light(light) {
                        Some(light) => export_light(light, &mut notes),
                        None => {
                            notes.push(LossyNote::Unsupported {
                                what: format!("{}: its light is not in the document", object.name),
                            });
                            ImportLight {
                                name: object.name.clone(),
                                kind: ImportLightKind::Point,
                                color: [1.0; 3],
                                intensity: 0.0,
                                range: None,
                            }
                        }
                    });
                    lights.len() - 1
                });
                ImportNodeData::Light(index)
            }
            ObjectData::Camera(camera) => {
                let index = *camera_index.entry(camera).or_insert_with(|| {
                    cameras.push(match doc.camera(camera) {
                        Some(camera) => export_camera(camera),
                        None => {
                            notes.push(LossyNote::Unsupported {
                                what: format!("{}: its camera is not in the document", object.name),
                            });
                            ImportCamera {
                                name: object.name.clone(),
                                fov_y: Some(std::f32::consts::FRAC_PI_4),
                                ortho_width: None,
                                clip_near: 0.1,
                                clip_far: None,
                            }
                        }
                    });
                    cameras.len() - 1
                });
                ImportNodeData::Camera(index)
            }
            ObjectData::Empty => ImportNodeData::Empty,
            // The armature's own node; its bones follow every object's, as
            // nodes of their own under it. See below.
            ObjectData::Armature(_) => ImportNodeData::Empty,
        };
        nodes.push(ExportNode {
            name: object.name.clone(),
            // Filled in below: an object may name a parent that comes after it
            // in the arena, and an index into a half-built list would be wrong.
            parent: None,
            // **Not `object.transform`.** The document composes a world
            // transform as `parent_world · parent_inverse · local`, where the
            // inverse is where the parent stood at the moment of parenting —
            // that is what keeps dragging one object onto another from
            // teleporting it. A file's child transform is relative to its
            // parent with nothing in between, so the two have to be folded
            // together here or every parented object leaves at the wrong place.
            transform: if object.parent.is_some() {
                kreate_math::DTransform::from_affine(
                    object.parent_inverse * object.transform.to_affine(),
                )
            } else {
                object.transform
            },
            data,
            skin: None,
            morph_weights: match data {
                ImportNodeData::Mesh(m) => morph_targets
                    .get(m)
                    .map(|names| {
                        names
                            .iter()
                            .map(|n| {
                                object
                                    .shape_keys
                                    .iter()
                                    .find(|k| k.name == *n)
                                    .map_or(0.0, |k| k.value)
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                _ => Vec::new(),
            },
        });
        if !object.visible {
            // Written anyway. Visibility is a viewport state and not a property
            // of the model, and a user who hid a wall to work behind it would
            // not expect the wall to be missing from the file.
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "{}: hidden in the viewport, and written anyway",
                    object.name
                ),
            });
        }
    }

    for (index, (_, object)) in doc.objects().enumerate() {
        let Some(parent) = object.parent else {
            continue;
        };
        nodes[index].parent = node_of.get(&parent).copied();
        if nodes[index].parent.is_none() {
            notes.push(LossyNote::Unsupported {
                what: format!("{}: its parent is not in the document", object.name),
            });
        }
    }

    // Bones, after every object so that object `i` is still node `i`: a node
    // each, under its parent bone or the armature, placed as posed now. A
    // joint in glTF is a node like any other, and that is what a reader that
    // knows nothing of skins sees too: the skeleton, standing as it stands.
    let mut bone_nodes: std::collections::HashMap<ObjectId, Vec<usize>> =
        std::collections::HashMap::new();
    for (id, object) in doc.objects() {
        let Some((_, armature)) = doc.armature_of(id) else {
            continue;
        };
        let posed = kreate_scene::armature::posed(armature, &object.pose);
        let mut made = Vec::with_capacity(armature.bones.len());
        for (i, bone) in armature.bones.iter().enumerate() {
            let (parent, relative) = match bone.parent {
                Some(p) => (made.get(p).copied(), posed[p].inverse() * posed[i]),
                None => (node_of.get(&id).copied(), posed[i]),
            };
            made.push(nodes.len());
            nodes.push(ExportNode {
                name: bone.name.clone(),
                parent,
                transform: kreate_math::DTransform::from_affine(relative),
                data: ImportNodeData::Empty,
                skin: None,
                morph_weights: Vec::new(),
            });
        }
        bone_nodes.insert(id, made);
    }
    // An object hanging from a bone hangs from that bone's node: its
    // transform is already relative to the bone's frame, and the bone's
    // channels then carry it — a part riding a joint moves in the file as it
    // does here.
    for (index, (_, object)) in doc.objects().enumerate() {
        let (Some(parent), Some(bone)) = (object.parent, object.parent_bone.as_deref()) else {
            continue;
        };
        let node = doc
            .armature_of(parent)
            .and_then(|(_, a)| a.bone_index(bone))
            .and_then(|b| bone_nodes.get(&parent)?.get(b).copied());
        if let Some(node) = node {
            nodes[index].parent = Some(node);
        }
    }

    // Skins: each bound mesh names its armature's bones as joints.
    let mut skins = Vec::new();
    for (id, object) in doc.objects() {
        let Some(rig) = object.skin.and_then(|uid| doc.object_by_uid(uid)) else {
            continue;
        };
        let (Some((_, armature)), Some(joints), Some(node)) =
            (doc.armature_of(rig), bone_nodes.get(&rig), node_of.get(&id))
        else {
            continue;
        };
        let rig_world = doc.world_transform(rig);
        let mesh_world = doc.world_transform(id);
        let any_deform = armature.bones.iter().any(|b| b.deform);
        let deform_indices: Vec<usize> = armature
            .bones
            .iter()
            .enumerate()
            .filter(|(_, b)| !any_deform || b.deform)
            .map(|(i, _)| i)
            .collect();
        nodes[*node].skin = Some(skins.len());
        skins.push(crate::ir::ExportSkin {
            name: doc.object(rig).map(|o| o.name.clone()).unwrap_or_default(),
            joints: deform_indices.iter().map(|&i| joints[i]).collect(),
            joint_names: deform_indices
                .iter()
                .map(|&i| armature.bones[i].name.clone())
                .collect(),
            inverse_bind: deform_indices
                .iter()
                .map(|&i| (rig_world * armature.bones[i].rest()).inverse() * mesh_world)
                .collect(),
        });
    }

    let animations = export_animations(doc, &bone_nodes, &nodes, &morph_targets, &mut notes);
    let point_samples = export_point_samples(doc, &nodes);

    (
        ExportScene {
            meshes,
            materials,
            images,
            mesh_slots,
            lights,
            cameras,
            nodes,
            animations,
            skins,
            morph_targets,
            point_samples,
            frame_rate: (doc.playback.fps > 0.0).then_some(doc.playback.fps),
        },
        notes,
    )
}

/// The meshes whose shape plays over time, as their points frame by frame:
/// a baked cloth or soft body from its bake, and a skinned mesh or one with
/// shape keys moving from the document played at each frame of the range.
/// Only where the shape keeps the cage's point count — what a modifier stack
/// adds or takes away has no point to sample against.
fn export_point_samples(doc: &Document, nodes: &[ExportNode]) -> Vec<crate::ir::PointSamples> {
    let fps = if doc.playback.fps > 0.0 {
        doc.playback.fps
    } else {
        24.0
    };
    let start = doc.playback.start as f64;
    let mut out = Vec::new();
    let mesh_node = |index: usize| {
        matches!(
            nodes.get(index).map(|n| &n.data),
            Some(ImportNodeData::Mesh(_))
        )
    };
    // Baked cloth and soft bodies: the bake holds the points.
    let cache = &doc.physics_cache;
    for (index, (_, object)) in doc.objects().enumerate() {
        let Some(track) = cache.soft_of(object.uid) else {
            continue;
        };
        let Some(cage) = object.mesh().and_then(|m| doc.mesh(m)) else {
            continue;
        };
        if !mesh_node(index)
            || track
                .frames
                .iter()
                .any(|f| f.len() != cage.num_verts() as usize)
        {
            continue;
        }
        out.push(crate::ir::PointSamples {
            node: index,
            times: (0..track.frames.len())
                .map(|k| ((cache.start as f64 + k as f64 - start) / fps) as f32)
                .collect(),
            points: track.frames.iter().map(|f| f.to_vec()).collect(),
        });
    }
    // Skins and shape keys: the document played.
    let moving: Vec<(usize, kreate_scene::ObjectId)> = doc
        .objects()
        .enumerate()
        .filter(|(index, (_, o))| {
            mesh_node(*index)
                && cache.soft_of(o.uid).is_none()
                && (o.skin.is_some()
                    || o.action.and_then(|a| doc.action(a)).is_some_and(|a| {
                        a.curves.iter().any(|c| {
                            kreate_scene::animation::parse_shape_path(&c.path.property).is_some()
                        })
                    }))
        })
        .map(|(index, (id, _))| (index, id))
        .collect();
    if moving.is_empty() {
        return out;
    }
    let mut scene = doc.clone();
    let mut eval = kreate_scene::ModifierCache::new();
    let ctx = kreate_scene::modifier::EvalCtx::still();
    let frames: Vec<i32> =
        (doc.playback.start..=doc.playback.end.max(doc.playback.start)).collect();
    let mut samples: Vec<crate::ir::PointSamples> = moving
        .iter()
        .map(|(index, _)| crate::ir::PointSamples {
            node: *index,
            ..Default::default()
        })
        .collect();
    for f in &frames {
        scene.animate(*f as f64);
        for ((_, id), s) in moving.iter().zip(samples.iter_mut()) {
            let Some(cage) = scene
                .object(*id)
                .and_then(|o| o.mesh())
                .and_then(|m| scene.mesh(m))
            else {
                continue;
            };
            let count = cage.num_verts();
            if let Some(m) = eval
                .evaluated_base(&scene, *id, &ctx)
                .filter(|m| m.num_verts() == count)
            {
                s.times.push(((*f as f64 - start) / fps) as f32);
                s.points.push(m.positions().to_vec());
            }
        }
        eval.sweep();
    }
    out.extend(
        samples
            .into_iter()
            .filter(|s| s.times.len() == frames.len()),
    );
    out
}

/// The objects' actions as one clip, sampled from the document itself.
///
/// One clip for the scene rather than one per action, because that is what
/// plays: a viewer given several clips plays one, and an object missing from
/// it stands still.
///
/// Holds and straight lines on location and scale are exact on the union of
/// the keys, and written only there. Anything else — a Bézier, or a rotation,
/// which glTF interpolates as a quaternion and the document as Euler angles —
/// is sampled every frame, which is what Blender's exporter does by default.
///
/// Frame `start` is second zero, so a clip reimported into a scene with the
/// same range and rate lands on the frames it left from.
fn export_animations(
    doc: &Document,
    bone_nodes: &std::collections::HashMap<ObjectId, Vec<usize>>,
    nodes: &[ExportNode],
    morph_targets: &[Vec<String>],
    notes: &mut Vec<LossyNote>,
) -> Vec<crate::ir::ExportAnimation> {
    use kreate_scene::animation::Interpolation;
    const MOVES: [&str; 3] = ["location", "rotation_euler", "scale"];
    let fps = if doc.playback.fps > 0.0 {
        doc.playback.fps
    } else {
        24.0
    };
    // Keys before the range would be negative seconds; the clip starts at
    // whichever is earlier.
    let mut origin = doc.playback.start as f64;
    // A bake's first frame is on the clock too.
    if !doc.physics_cache.rigid.is_empty() {
        origin = origin.min(doc.physics_cache.start as f64);
    }
    for (_, object) in doc.objects() {
        if let Some(action) = object.action.and_then(|a| doc.action(a)) {
            // Bones' and shape keys' keys too: their tracks share the clip's
            // clock.
            for curve in action.curves.iter().filter(|c| {
                MOVES.contains(&c.path.property.as_ref())
                    || kreate_scene::animation::parse_bone_path(&c.path.property).is_some()
                    || kreate_scene::animation::parse_shape_path(&c.path.property).is_some()
            }) {
                if let Some(first) = curve.keys.first() {
                    origin = origin.min(first.frame);
                }
            }
        }
    }
    if origin < doc.playback.start as f64 {
        notes.push(LossyNote::Unsupported {
            what: format!(
                "keys before frame {} moved the clip's start to frame {origin}",
                doc.playback.start
            ),
        });
    }
    let mut tracks = Vec::new();
    // Baked rigid bodies move as the bake says, every frame of it — over
    // whatever their keys said, as they play.
    let cache = &doc.physics_cache;
    for (index, (_, object)) in doc.objects().enumerate() {
        let Some(track) = cache.rigid_of(object.uid) else {
            continue;
        };
        let transforms = track
            .frames
            .iter()
            .map(|t| {
                if object.parent.is_some() {
                    kreate_math::DTransform::from_affine(object.parent_inverse * t.to_affine())
                } else {
                    *t
                }
            })
            .collect();
        tracks.push(crate::ir::ExportTrack {
            node: index,
            times: (0..track.frames.len())
                .map(|k| ((cache.start as f64 + k as f64 - origin) / fps) as f32)
                .collect(),
            transforms,
            step: false,
            translation: true,
            rotation: true,
            scale: false,
        });
    }
    for (index, (_, object)) in doc.objects().enumerate() {
        if cache.rigid_of(object.uid).is_some() {
            continue;
        }
        let Some(action) = object.action.and_then(|a| doc.action(a)) else {
            continue;
        };
        let curves: Vec<_> = action
            .curves
            .iter()
            .filter(|c| MOVES.contains(&c.path.property.as_ref()) && !c.keys.is_empty())
            .collect();
        if curves.is_empty() {
            continue;
        }
        let moves = |p: &str| curves.iter().any(|c| c.path.property.as_ref() == p);
        // The interpolation that matters is each key's but the last's: it is
        // how the curve leaves a key, and nothing leaves the last one.
        let all = |kind: Interpolation| {
            curves.iter().all(|c| {
                c.keys[..c.keys.len() - 1]
                    .iter()
                    .all(|k| k.interpolation == kind)
            })
        };
        let step = all(Interpolation::Constant);
        let exact = step || (all(Interpolation::Linear) && !moves("rotation_euler"));
        let mut frames: Vec<f64> = curves
            .iter()
            .flat_map(|c| c.keys.iter().map(|k| k.frame))
            .collect();
        frames.sort_by(f64::total_cmp);
        frames.dedup_by(|a, b| (*a - *b).abs() < kreate_scene::animation::SAME_FRAME);
        if !exact {
            let (first, last) = (frames[0], frames[frames.len() - 1]);
            frames.extend(whole_frames(first, last));
            frames.sort_by(f64::total_cmp);
            frames.dedup_by(|a, b| (*a - *b).abs() < kreate_scene::animation::SAME_FRAME);
        }
        let transforms = frames
            .iter()
            .map(|frame| {
                let (mut t, mut angles) = (object.transform, object.angles());
                kreate_scene::animation::apply_to_object(action, *frame, &mut t, &mut angles);
                // Folded as the rest placement is: see `ExportNode::transform`.
                if object.parent.is_some() {
                    kreate_math::DTransform::from_affine(object.parent_inverse * t.to_affine())
                } else {
                    t
                }
            })
            .collect();
        tracks.push(crate::ir::ExportTrack {
            node: index,
            times: frames.iter().map(|f| ((f - origin) / fps) as f32).collect(),
            transforms,
            step,
            translation: moves("location"),
            rotation: moves("rotation_euler"),
            scale: moves("scale"),
        });
    }
    // Bones: every frame of the keyed range, each bone's placement under its
    // parent as the document poses it — IK and constraints included, which a
    // file has no place for and a viewer then plays as they looked.
    for (id, object) in doc.objects() {
        let (Some(action), Some((_, armature)), Some(joints)) = (
            object.action.and_then(|a| doc.action(a)),
            doc.armature_of(id),
            bone_nodes.get(&id),
        ) else {
            continue;
        };
        let keyed: Vec<f64> = action
            .curves
            .iter()
            .filter(|c| kreate_scene::animation::parse_bone_path(&c.path.property).is_some())
            .flat_map(|c| c.keys.iter().map(|k| k.frame))
            .collect();
        let (Some(first), Some(last)) = (
            keyed.iter().copied().reduce(f64::min),
            keyed.iter().copied().reduce(f64::max),
        ) else {
            continue;
        };
        let frames = every_frame(first, last);
        let poses: Vec<Vec<kreate_math::DAffine3>> = frames
            .iter()
            .map(|frame| {
                let mut pose = object.pose.clone();
                kreate_scene::animation::apply_to_pose(action, *frame, &mut pose);
                kreate_scene::armature::posed(armature, &pose)
            })
            .collect();
        // A robot this armature poses: its joints move with the bones, and
        // its links with them, so the joints' nodes play too.
        if matches!(
            object.robot,
            Some(kreate_scene::robot::RobotPart::Rig { .. })
        ) {
            let readings: Vec<Vec<kreate_scene::robot::RigReading>> = frames
                .iter()
                .map(|frame| {
                    let mut pose = object.pose.clone();
                    kreate_scene::animation::apply_to_pose(action, *frame, &mut pose);
                    doc.rig_readings(id, &pose)
                })
                .collect();
            let order: Vec<ObjectId> = doc.objects().map(|(o, _)| o).collect();
            for (k, reading) in readings.first().into_iter().flatten().enumerate() {
                let Some(node) = order.iter().position(|o| *o == reading.joint) else {
                    continue;
                };
                let Some(joint) = doc.object(reading.joint) else {
                    continue;
                };
                tracks.push(crate::ir::ExportTrack {
                    node,
                    times: frames.iter().map(|f| ((f - origin) / fps) as f32).collect(),
                    transforms: readings
                        .iter()
                        .map(|r| {
                            let t = r.get(k).map_or(joint.transform, |r| r.placed);
                            // Folded as the rest placement is.
                            if joint.parent.is_some() {
                                kreate_math::DTransform::from_affine(
                                    joint.parent_inverse * t.to_affine(),
                                )
                            } else {
                                t
                            }
                        })
                        .collect(),
                    step: false,
                    translation: true,
                    rotation: true,
                    scale: false,
                });
            }
        }
        for (i, bone) in armature.bones.iter().enumerate() {
            let Some(node) = joints.get(i) else { continue };
            tracks.push(crate::ir::ExportTrack {
                node: *node,
                times: frames.iter().map(|f| ((f - origin) / fps) as f32).collect(),
                transforms: poses
                    .iter()
                    .map(|p| {
                        kreate_math::DTransform::from_affine(match bone.parent {
                            Some(parent) => p[parent].inverse() * p[i],
                            None => p[i],
                        })
                    })
                    .collect(),
                step: false,
                translation: true,
                rotation: true,
                scale: true,
            });
        }
    }
    // Shape keys: every frame of the keyed range, as the weights of the
    // node's morph targets.
    let mut weights = Vec::new();
    for (index, (_, object)) in doc.objects().enumerate() {
        let (Some(action), Some(ImportNodeData::Mesh(m))) = (
            object.action.and_then(|a| doc.action(a)),
            nodes.get(index).map(|n| n.data),
        ) else {
            continue;
        };
        let Some(names) = morph_targets.get(m).filter(|n| !n.is_empty()) else {
            continue;
        };
        let keyed: Vec<f64> = action
            .curves
            .iter()
            .filter(|c| {
                kreate_scene::animation::parse_shape_path(&c.path.property)
                    .is_some_and(|n| names.iter().any(|k| k == n))
            })
            .flat_map(|c| c.keys.iter().map(|k| k.frame))
            .collect();
        let (Some(first), Some(last)) = (
            keyed.iter().copied().reduce(f64::min),
            keyed.iter().copied().reduce(f64::max),
        ) else {
            continue;
        };
        let frames = every_frame(first, last);
        let values = frames
            .iter()
            .map(|frame| {
                let mut keys = object.shape_keys.clone();
                kreate_scene::animation::apply_to_shapes(action, *frame, &mut keys);
                names
                    .iter()
                    .map(|n| keys.iter().find(|k| k.name == *n).map_or(0.0, |k| k.value))
                    .collect()
            })
            .collect();
        weights.push(crate::ir::ExportWeights {
            node: index,
            times: frames.iter().map(|f| ((f - origin) / fps) as f32).collect(),
            values,
        });
    }
    for (_, o) in doc.objects() {
        if !o.drivers.is_empty() {
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "{}: its drivers have no place in glTF; it was written as it stands now",
                    o.name
                ),
            });
        }
    }
    for (_, m) in doc.materials() {
        if m.action.is_some() {
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "{}: a material's animation has no place in glTF and was not written",
                    m.name
                ),
            });
        }
    }
    for (_, c) in doc.cameras() {
        if c.action.is_some() {
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "{}: a camera lens's animation has no place in glTF and was not written; \
                     where the camera goes was",
                    c.name
                ),
            });
        }
    }
    for (_, l) in doc.lights() {
        if l.action.is_some() {
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "{}: a light's animation has no place in glTF and was not written",
                    l.name
                ),
            });
        }
    }
    let mut out = Vec::new();
    if !tracks.is_empty() || !weights.is_empty() {
        out.push(crate::ir::ExportAnimation {
            name: "Animation".into(),
            tracks,
            weights,
        });
    }

    // Export every additional animation clip stored as an NLA strip on any
    // object (such as multi-clip character imports or pushed-down actions) as
    // its own named ExportAnimation clip.
    let mut exported_actions: std::collections::HashSet<kreate_scene::ActionId> =
        doc.objects().filter_map(|(_, o)| o.action).collect();
    let mut extra_clips: Vec<(kreate_scene::ActionId, String)> = Vec::new();
    for (_, object) in doc.objects() {
        for strip in &object.nla {
            if exported_actions.insert(strip.action) {
                if let Some(act) = doc.action(strip.action) {
                    extra_clips.push((strip.action, act.name.clone()));
                }
            }
        }
    }
    for (act_id, clip_name) in extra_clips {
        let Some(action) = doc.action(act_id) else {
            continue;
        };
        let mut clip_origin = doc.playback.start as f64;
        for curve in action.curves.iter().filter(|c| {
            MOVES.contains(&c.path.property.as_ref())
                || kreate_scene::animation::parse_bone_path(&c.path.property).is_some()
                || kreate_scene::animation::parse_shape_path(&c.path.property).is_some()
        }) {
            if let Some(first) = curve.keys.first() {
                clip_origin = clip_origin.min(first.frame);
            }
        }
        let mut clip_tracks = Vec::new();
        let mut clip_weights = Vec::new();
        for (index, (id, object)) in doc.objects().enumerate() {
            if !object.nla.iter().any(|s| s.action == act_id) {
                continue;
            }
            // Object transform tracks
            let curves: Vec<_> = action
                .curves
                .iter()
                .filter(|c| MOVES.contains(&c.path.property.as_ref()) && !c.keys.is_empty())
                .collect();
            if !curves.is_empty() {
                let moves = |p: &str| curves.iter().any(|c| c.path.property.as_ref() == p);
                let mut frames: Vec<f64> = curves
                    .iter()
                    .flat_map(|c| c.keys.iter().map(|k| k.frame))
                    .collect();
                frames.sort_by(f64::total_cmp);
                frames.dedup();
                if let (Some(&first), Some(&last)) = (frames.first(), frames.last()) {
                    let sampled = every_frame(first, last);
                    let transforms: Vec<_> = sampled
                        .iter()
                        .map(|&frame| {
                            let (mut t, mut angles) = (object.transform, object.angles());
                            kreate_scene::animation::apply_to_object(
                                action,
                                frame,
                                &mut t,
                                &mut angles,
                            );
                            if object.parent.is_some() {
                                kreate_math::DTransform::from_affine(
                                    object.parent_inverse * t.to_affine(),
                                )
                            } else {
                                t
                            }
                        })
                        .collect();
                    clip_tracks.push(crate::ir::ExportTrack {
                        node: index,
                        times: sampled
                            .iter()
                            .map(|f| ((f - clip_origin) / fps) as f32)
                            .collect(),
                        transforms,
                        step: false,
                        translation: moves("location"),
                        rotation: moves("rotation_euler"),
                        scale: moves("scale"),
                    });
                }
            }
            // Armature bone pose tracks
            if let (Some((_, armature)), Some(joints)) = (doc.armature_of(id), bone_nodes.get(&id))
            {
                let keyed: Vec<f64> = action
                    .curves
                    .iter()
                    .filter(|c| {
                        kreate_scene::animation::parse_bone_path(&c.path.property).is_some()
                    })
                    .flat_map(|c| c.keys.iter().map(|k| k.frame))
                    .collect();
                if let (Some(first), Some(last)) = (
                    keyed.iter().copied().reduce(f64::min),
                    keyed.iter().copied().reduce(f64::max),
                ) {
                    let frames = every_frame(first, last);
                    let poses: Vec<Vec<kreate_math::DAffine3>> = frames
                        .iter()
                        .map(|frame| {
                            let mut pose = kreate_scene::armature::Pose::default();
                            kreate_scene::animation::apply_to_pose(action, *frame, &mut pose);
                            kreate_scene::armature::posed(armature, &pose)
                        })
                        .collect();
                    for (i, bone) in armature.bones.iter().enumerate() {
                        let Some(node) = joints.get(i) else { continue };
                        clip_tracks.push(crate::ir::ExportTrack {
                            node: *node,
                            times: frames
                                .iter()
                                .map(|f| ((f - clip_origin) / fps) as f32)
                                .collect(),
                            transforms: poses
                                .iter()
                                .map(|p| {
                                    kreate_math::DTransform::from_affine(match bone.parent {
                                        Some(parent) => p[parent].inverse() * p[i],
                                        None => p[i],
                                    })
                                })
                                .collect(),
                            step: false,
                            translation: true,
                            rotation: true,
                            scale: true,
                        });
                    }
                }
            }
            // Shape-key morph weight tracks
            if let Some(ImportNodeData::Mesh(m)) = nodes.get(index).map(|n| n.data) {
                if let Some(names) = morph_targets.get(m).filter(|n| !n.is_empty()) {
                    let keyed: Vec<f64> = action
                        .curves
                        .iter()
                        .filter(|c| {
                            kreate_scene::animation::parse_shape_path(&c.path.property)
                                .is_some_and(|n| names.iter().any(|k| k == n))
                        })
                        .flat_map(|c| c.keys.iter().map(|k| k.frame))
                        .collect();
                    if let (Some(first), Some(last)) = (
                        keyed.iter().copied().reduce(f64::min),
                        keyed.iter().copied().reduce(f64::max),
                    ) {
                        let frames = every_frame(first, last);
                        let values = frames
                            .iter()
                            .map(|frame| {
                                let mut keys = object.shape_keys.clone();
                                kreate_scene::animation::apply_to_shapes(action, *frame, &mut keys);
                                names
                                    .iter()
                                    .map(|n| {
                                        keys.iter().find(|k| k.name == *n).map_or(0.0, |k| k.value)
                                    })
                                    .collect()
                            })
                            .collect();
                        clip_weights.push(crate::ir::ExportWeights {
                            node: index,
                            times: frames
                                .iter()
                                .map(|f| ((f - clip_origin) / fps) as f32)
                                .collect(),
                            values,
                        });
                    }
                }
            }
        }
        if !clip_tracks.is_empty() || !clip_weights.is_empty() {
            out.push(crate::ir::ExportAnimation {
                name: if clip_name.is_empty() {
                    "Clip".into()
                } else {
                    clip_name
                },
                tracks: clip_tracks,
                weights: clip_weights,
            });
        }
    }
    out
}

/// One light, in the units an interchange format writes.
///
/// §2.2's decision paying off in the direction it was made for: the datablock's
/// candela and lux go out unconverted, so a file that comes back says the same
/// numbers it arrived with.
fn export_light(light: &kreate_scene::Light, notes: &mut Vec<LossyNote>) -> ImportLight {
    let kind = match light.kind {
        kreate_scene::LightKind::Point { .. } => ImportLightKind::Point,
        kreate_scene::LightKind::Sun { .. } => ImportLightKind::Directional,
        kreate_scene::LightKind::Spot {
            cone_angle, blend, ..
        } => {
            let outer = (cone_angle * 0.5) as f32;
            ImportLightKind::Spot {
                // The inverse of what `build_into` does on the way in: a full
                // cone and a blend fraction become two half-angles. Exact in
                // both directions, which is why the shape survives even though
                // the parameterisation does not.
                inner: outer * (1.0 - blend.clamp(0.0, 1.0) as f32),
                outer,
            }
        }
        kreate_scene::LightKind::Area { shape, .. } => {
            // Its shape, in nits, for a format that has area lights (USD).
            // glTF has none, and writes the nearest thing that is not a lie:
            // a point of the same axial candela from the same place — losing
            // the shape, and with it the soft shadow.
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "{}: an area light — glTF writes it as a point light of the same axial intensity",
                    light.name
                ),
            });
            let (width, height, round) = match shape {
                kreate_scene::AreaShape::Rect { width, height } => (width, height, false),
                kreate_scene::AreaShape::Disc { radius } => (2.0 * radius, 2.0 * radius, true),
                kreate_scene::AreaShape::Ellipse { width, height } => (width, height, true),
            };
            ImportLightKind::Area {
                width: width as f32,
                height: height as f32,
                round,
            }
        }
    };
    if light.exposure != 0.0 {
        // glTF has one number where the datablock has two. Folded rather than
        // dropped — the amount of light is what the file is for — and said,
        // because a round trip brings back the product with the stops at zero.
        notes.push(LossyNote::Unsupported {
            what: format!(
                "{}: its {:+.2} stops were folded into the intensity",
                light.name, light.exposure
            ),
        });
    }
    if light.kind.is_soft() {
        notes.push(LossyNote::Unsupported {
            what: format!(
                "{}: the source's size was dropped; glTF's lights have no size",
                light.name
            ),
        });
    }
    // A temperature's colour is as bright as white, so some of it is over
    // one; the file's is a tint, and what is over goes to the brightness.
    let tint = light.tint().to_array();
    let over = match light.temperature {
        Some(_) => tint.iter().copied().fold(f32::MIN_POSITIVE, f32::max),
        None => 1.0,
    };
    ImportLight {
        name: light.name.clone(),
        kind,
        color: tint.map(|c| c / over),
        // An area light's nits become candela here, which is the one kind whose
        // unit changes on the way out — because the kind it is being written as
        // is a different kind.
        intensity: match light.kind {
            kreate_scene::LightKind::Area { .. } => light.effective_intensity(),
            _ => light.axial_candela().unwrap_or(light.effective_intensity()),
        } as f32
            * over,
        // No cutoff. The datablock has no artist-set distance yet (§7.8), and
        // the one the application derives from the display's black point is a
        // property of how the picture is being shown, not of the lamp.
        range: None,
    }
}

/// One camera, as much of it as glTF holds.
fn export_camera(camera: &kreate_scene::Camera) -> ImportCamera {
    // The camera's own sensor is the frame to measure the angle against. Any
    // other aspect would be the aspect of whatever this session happens to be
    // rendering, which is not a property of the camera.
    let aspect = camera.sensor_width_mm / camera.sensor_height_mm;
    let perspective = matches!(camera.projection, kreate_scene::Projection::Perspective);
    ImportCamera {
        name: camera.name.clone(),
        fov_y: perspective.then(|| camera.fov_y(aspect) as f32),
        ortho_width: (!perspective).then_some(camera.ortho_scale as f32),
        clip_near: camera.clip_near as f32,
        clip_far: Some(camera.clip_far as f32),
    }
}
