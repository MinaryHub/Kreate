//! A material is a datablock, and a face points at a slot rather than at it.
//!
//! §1.4's argument again, with one addition the others did not need. A mesh's
//! faces already carry a `material_index`, and that index has to mean something
//! — so the question is what it indexes.
//!
//! **A per-mesh slot list, not the document's arena.** Two reasons, and either
//! alone would settle it: a `MeshData` has to be transferable between
//! documents, where an arena id means nothing; and `edit::join` already offsets
//! each part's indices as it merges meshes, which is only coherent against a
//! list that belongs to the mesh.
//!
//! **Slots on the mesh, overrides on the object.** A linked copy shares the
//! mesh, so it shares the slots — assigning a material to one copy assigns it
//! to all of them, which is what an artist means by "the material of this
//! chair". The override is how one copy differs, and it is modelled now
//! because retrofitting it means auditing every material lookup.

use kreate_scene::document::{Object, ObjectData};
use kreate_scene::{Document, Material, MeshId};

fn cube(doc: &mut Document) -> (MeshId, kreate_scene::ObjectId) {
    let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    let object = doc.add_object(Object::new("Cube", ObjectData::Mesh(mesh)));
    (mesh, object)
}

fn red(doc: &mut Document) -> kreate_scene::MaterialId {
    doc.add_material(Material {
        name: "Red".into(),
        base_color: kreate_math::SceneRgb::new(0.8, 0.1, 0.1),
        ..Material::default()
    })
}

fn blue(doc: &mut Document) -> kreate_scene::MaterialId {
    doc.add_material(Material {
        name: "Blue".into(),
        base_color: kreate_math::SceneRgb::new(0.1, 0.1, 0.8),
        ..Material::default()
    })
}

#[test]
fn a_fresh_mesh_has_no_material_and_that_is_a_state() {
    // Every cube anybody adds. Answering `None` rather than inventing a
    // default here keeps the decision in one place: the renderer draws an
    // unassigned surface with its own default, and the document does not
    // pretend somebody chose one.
    let mut doc = Document::new();
    let (mesh, object) = cube(&mut doc);
    assert!(doc.mesh_slots(mesh).is_empty());
    assert!(doc.material_at(object, 0).is_none());
}

#[test]
fn a_material_gets_an_identity_like_every_other_datablock() {
    // It had none until now, which meant a curve could not target one and a
    // file could not name one.
    let mut doc = Document::new();
    let id = red(&mut doc);
    let uid = doc.material_uid(id).expect("an identity");
    assert!(!uid.is_none());
    assert_eq!(doc.material_by_uid(uid), Some(id));
}

#[test]
fn materials_count_separately_from_every_other_kind() {
    // One counter per kind, so the numbers stay small and a person reading a
    // file can match a curve to its target by eye.
    let mut doc = Document::new();
    let material = red(&mut doc);
    let light = doc.add_light(kreate_scene::Light::new("Lamp"));
    assert_eq!(doc.material_uid(material), doc.light_uid(light));
}

#[test]
fn a_face_index_names_a_slot_and_the_slot_names_the_material() {
    // The indirection this commit exists for. A face carries a small integer,
    // the mesh carries the list, and the document carries the material.
    let mut doc = Document::new();
    let (mesh, object) = cube(&mut doc);
    let red = red(&mut doc);
    let blue = blue(&mut doc);

    assert!(doc.set_mesh_slots(mesh, vec![Some(red), Some(blue)]));
    assert_eq!(
        doc.material_at(object, 0).map(|m| m.name.as_str()),
        Some("Red")
    );
    assert_eq!(
        doc.material_at(object, 1).map(|m| m.name.as_str()),
        Some("Blue")
    );
}

#[test]
fn a_slot_past_the_end_is_nothing_rather_than_a_panic() {
    // Reachable from an imported mesh whose faces point past what the importer
    // filled in, and from a mesh whose slots were shortened. Nothing is the
    // same answer an unassigned slot gives, and the renderer already handles
    // that.
    let mut doc = Document::new();
    let (mesh, object) = cube(&mut doc);
    let red = red(&mut doc);
    doc.set_mesh_slots(mesh, vec![Some(red)]);

    assert!(doc.material_at(object, 1).is_none());
    assert!(doc.material_at(object, 99).is_none());
}

#[test]
fn assigning_a_high_slot_grows_the_list_rather_than_refusing() {
    // An imported mesh with a face pointing at slot three is exactly the case
    // this has to cope with. Refusing would lose the assignment rather than
    // the index, which is the wrong half to drop.
    let mut doc = Document::new();
    let (mesh, object) = cube(&mut doc);
    let blue = blue(&mut doc);

    assert!(doc.set_mesh_slot(mesh, 3, Some(blue)));
    assert_eq!(doc.mesh_slots(mesh).len(), 4);
    assert!(doc.material_at(object, 0).is_none());
    assert_eq!(
        doc.material_at(object, 3).map(|m| m.name.as_str()),
        Some("Blue")
    );
}

#[test]
fn two_linked_copies_share_their_mesh_and_so_share_its_materials() {
    // §1.4's whole argument, at the material. Assigning to one copy assigns to
    // both, which is what an artist means by "the material of this chair" —
    // and it is why the slots are on the mesh.
    let mut doc = Document::new();
    let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    let left = doc.add_object(Object::new("Left", ObjectData::Mesh(mesh)));
    let right = doc.add_object(Object::new("Right", ObjectData::Mesh(mesh)));
    let red = red(&mut doc);

    doc.set_mesh_slot(mesh, 0, Some(red));
    assert_eq!(
        doc.material_at(left, 0).map(|m| m.name.as_str()),
        Some("Red")
    );
    assert_eq!(
        doc.material_at(right, 0).map(|m| m.name.as_str()),
        Some("Red")
    );
}

#[test]
fn an_object_can_override_one_slot_and_leave_the_rest() {
    // The case the override exists for: two linked copies of a chair, one of
    // them upholstered differently. The override is per slot, so the other
    // slots still come from the mesh.
    let mut doc = Document::new();
    let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    let left = doc.add_object(Object::new("Left", ObjectData::Mesh(mesh)));
    let right = doc.add_object(Object::new("Right", ObjectData::Mesh(mesh)));
    let red = red(&mut doc);
    let blue = blue(&mut doc);
    doc.set_mesh_slots(mesh, vec![Some(red), Some(red)]);

    doc.object_mut(right).expect("right").material_overrides = vec![Some(blue)];

    assert_eq!(
        doc.material_at(left, 0).map(|m| m.name.as_str()),
        Some("Red")
    );
    assert_eq!(
        doc.material_at(right, 0).map(|m| m.name.as_str()),
        Some("Blue")
    );
    // The slot the object says nothing about still comes from the mesh.
    assert_eq!(
        doc.material_at(right, 1).map(|m| m.name.as_str()),
        Some("Red")
    );
}

#[test]
fn an_override_of_none_falls_through_to_the_mesh() {
    // `Some(None)` and a missing entry mean the same thing, which they have to:
    // the list is positional, so overriding slot one requires an entry for slot
    // zero, and that entry must not mean "this slot has no material".
    //
    // An object that wanted to *remove* a material would clear the mesh's slot
    // or be given a different mesh. Making a hole in the override list mean
    // "nothing" would leave no way to say "as the mesh says", which is the
    // answer needed far more often.
    let mut doc = Document::new();
    let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    let object = doc.add_object(Object::new("Cube", ObjectData::Mesh(mesh)));
    let red = red(&mut doc);
    let blue = blue(&mut doc);
    doc.set_mesh_slots(mesh, vec![Some(red), Some(red)]);

    doc.object_mut(object).expect("object").material_overrides = vec![None, Some(blue)];
    assert_eq!(
        doc.material_at(object, 0).map(|m| m.name.as_str()),
        Some("Red"),
        "a hole in the override list should fall through"
    );
    assert_eq!(
        doc.material_at(object, 1).map(|m| m.name.as_str()),
        Some("Blue")
    );
}

#[test]
fn an_object_with_no_mesh_has_no_material() {
    // An empty, a camera, a light. Not an error: asking is reasonable and the
    // answer is nothing.
    let mut doc = Document::new();
    let empty = doc.add_object(Object::new("Empty", ObjectData::Empty));
    assert!(doc.material_at(empty, 0).is_none());

    // But an override still answers, because an override is the object's and
    // does not go through the mesh. That is not a special case — it falls out
    // of the rule, and pinning it means the rule cannot be reordered without
    // somebody noticing.
    let red = red(&mut doc);
    doc.object_mut(empty).expect("empty").material_overrides = vec![Some(red)];
    assert_eq!(
        doc.material_at(empty, 0).map(|m| m.name.as_str()),
        Some("Red")
    );
}

#[test]
fn the_base_colour_is_a_reflectance_and_says_so() {
    // §2.1's discipline, applied to the field it was missing from. This was
    // `[f32; 4]`, which says nothing about the space it is in — and both of
    // the colour bugs that discipline was introduced after were a value in the
    // wrong one.
    let material = Material::default();
    assert!(material.base_color.is_display_representable());
    assert_eq!(material.alpha, 1.0);
    // Opacity travels beside the colour rather than in it: a transfer function
    // applies to three channels and never to the fourth.
    let glass = Material {
        base_color: kreate_math::SceneRgb::new(0.9, 0.95, 1.0),
        alpha: 0.1,
        ..Material::default()
    };
    assert_eq!(glass.base_color.to_array().len(), 3);
    assert_eq!(glass.alpha, 0.1);
}

#[test]
fn editing_a_material_edits_it_for_every_object_using_it() {
    // The datablock's whole point, and the thing a per-object copy would lose.
    let mut doc = Document::new();
    let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    let a = doc.add_object(Object::new("A", ObjectData::Mesh(mesh)));
    let b = doc.add_object(Object::new("B", ObjectData::Mesh(mesh)));
    let red = red(&mut doc);
    doc.set_mesh_slot(mesh, 0, Some(red));

    doc.material_mut(red).expect("red").roughness = 0.12;
    assert_eq!(doc.material_at(a, 0).map(|m| m.roughness), Some(0.12));
    assert_eq!(doc.material_at(b, 0).map(|m| m.roughness), Some(0.12));
    assert_eq!(doc.material_count(), 1, "the material was copied");
}

#[test]
fn slots_belong_to_the_mesh_and_not_to_the_document() {
    // Which is what makes a `MeshData` transferable: the face indices mean
    // something relative to the mesh they came with, and nothing relative to
    // an arena in some other document.
    let mut doc = Document::new();
    let one = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    let two = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    let red = red(&mut doc);
    let blue = blue(&mut doc);
    doc.set_mesh_slot(one, 0, Some(red));
    doc.set_mesh_slot(two, 0, Some(blue));

    let first = doc.add_object(Object::new("One", ObjectData::Mesh(one)));
    let second = doc.add_object(Object::new("Two", ObjectData::Mesh(two)));
    assert_eq!(
        doc.material_at(first, 0).map(|m| m.name.as_str()),
        Some("Red")
    );
    assert_eq!(
        doc.material_at(second, 0).map(|m| m.name.as_str()),
        Some("Blue")
    );
}

#[test]
fn setting_slots_on_a_mesh_that_is_gone_is_refused_rather_than_ignored() {
    // A caller holding a stale id should learn about it. Silently doing
    // nothing is how a material assignment disappears with no error.
    let mut doc = Document::new();
    let stranger = Document::new().add_mesh(kreate_mesh::primitives::cube(1.0));
    assert!(!doc.set_mesh_slots(stranger, vec![None]));
    assert!(!doc.set_mesh_slot(stranger, 0, None));
}

// --- the base colour texture ----------------------------------------------
//
// The application opens the file and adds the datablock; the operator makes the
// *link*. Everything below is about the link, because that is the part an undo
// step holds and the part a script can get wrong.

use kreate_ops::operator::Context;
use kreate_ops::{History, OperatorRegistry, PropertyMap, PropertyValue};

fn wired() -> (OperatorRegistry, History, Document, Context) {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    (
        registry,
        History::new(),
        Document::new(),
        Context::default(),
    )
}

/// A cube whose first slot holds a material, selected and active.
fn a_cube_with_a_material(doc: &mut Document) -> kreate_scene::MaterialId {
    let (mesh, object) = cube(doc);
    let material = red(doc);
    doc.set_mesh_slot(mesh, 0, Some(material));
    doc.selection.add(object);
    material
}

fn an_image(doc: &mut Document) -> kreate_scene::document::ImageId {
    doc.add_image(kreate_scene::Image::new(
        "Bricks",
        4,
        4,
        kreate_scene::PixelFormat::Rgba8,
    ))
}

fn set_image(
    registry: &OperatorRegistry,
    history: &mut History,
    doc: &mut Document,
    ctx: &Context,
    uid: &str,
) {
    let mut params = PropertyMap::new();
    params.set("uid", PropertyValue::Text(uid.to_string()));
    history
        .dispatch(registry, doc, ctx, "material.set_image", &params)
        .expect("the operator ran");
}

#[test]
fn a_texture_arrives_and_can_be_taken_off_again() {
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    let image = an_image(&mut doc);
    let uid = doc.image_uid(image).expect("an identity").raw().to_string();

    set_image(&registry, &mut history, &mut doc, &ctx, &uid);
    assert_eq!(
        doc.material(material).unwrap().base_color_image,
        Some(image)
    );

    // Empty rather than a second operator, the same way a world goes back to a
    // colour: one thing to undo and one place the rule lives.
    set_image(&registry, &mut history, &mut doc, &ctx, "");
    assert_eq!(doc.material(material).unwrap().base_color_image, None);
}

#[test]
fn undoing_gives_the_material_back_the_texture_it_had() {
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    let image = an_image(&mut doc);
    let uid = doc.image_uid(image).expect("an identity").raw().to_string();

    set_image(&registry, &mut history, &mut doc, &ctx, &uid);
    set_image(&registry, &mut history, &mut doc, &ctx, "");
    assert!(history.undo(&mut doc), "there was nothing to undo");
    assert_eq!(
        doc.material(material).unwrap().base_color_image,
        Some(image),
        "undo did not give the texture back"
    );
    // And the datablock is still there either way — undoing a link must not
    // delete an image another material may have started using.
    assert!(doc.image(image).is_some());
}

#[test]
fn a_uid_naming_an_image_that_is_not_here_is_refused() {
    // A parameter from a script or a stale redo. A material pointing at nothing
    // is worse than one that declined to change: the first draws a hole and the
    // second draws what it drew before.
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    let image = an_image(&mut doc);
    let uid = doc.image_uid(image).expect("an identity").raw().to_string();
    set_image(&registry, &mut history, &mut doc, &ctx, &uid);

    let depth = history.entries().len();
    for nobody in ["999999", "not a number"] {
        let mut params = PropertyMap::new();
        params.set("uid", PropertyValue::Text(nobody.to_string()));
        let told = history
            .dispatch(&registry, &mut doc, &ctx, "material.set_image", &params)
            .expect_err(nobody)
            .to_string();
        assert!(told.contains(nobody), "{told}");
    }
    assert_eq!(
        doc.material(material).unwrap().base_color_image,
        Some(image),
        "a refused uid changed the material"
    );
    assert_eq!(
        history.entries().len(),
        depth,
        "a refused uid left a step to undo"
    );
}

#[test]
fn the_parameters_that_read_a_material_back_leave_it_alone() {
    // The panel writes what it read. If the two disagree, opening the tab
    // changes the document — which is how a value drifts with nobody touching
    // it.
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    let image = an_image(&mut doc);
    let uid = doc.image_uid(image).expect("an identity").raw().to_string();
    set_image(&registry, &mut history, &mut doc, &ctx, &uid);

    let read = kreate_ops::ops::object::material_image_params(
        &doc,
        doc.material(material).expect("a material"),
        0,
        kreate_scene::MaterialMap::BaseColor,
    );
    assert_eq!(read.uid, uid);
    set_image(&registry, &mut history, &mut doc, &ctx, &read.uid);
    assert_eq!(
        doc.material(material).unwrap().base_color_image,
        Some(image)
    );
}

// --- getting the first material -------------------------------------------

fn new_material(
    registry: &OperatorRegistry,
    history: &mut History,
    doc: &mut Document,
    ctx: &Context,
) {
    history
        .dispatch(registry, doc, ctx, "material.new", &PropertyMap::new())
        .expect("the operator ran");
}

/// The same, for the cases where the operator is expected to decline: with
/// the reason, as one that is made by its name needs no object at all.
fn new_material_refused(
    registry: &OperatorRegistry,
    history: &mut History,
    doc: &mut Document,
    ctx: &Context,
) {
    assert!(
        history
            .dispatch(registry, doc, ctx, "material.new", &PropertyMap::new())
            .is_err(),
        "the operator ran where it should have declined"
    );
}

#[test]
fn a_mesh_with_no_material_can_be_given_one() {
    // The gap that made every material control unreachable: a mesh starts with
    // no material, and until this operator existed nothing created one.
    let (registry, mut history, mut doc, ctx) = wired();
    let (mesh, object) = cube(&mut doc);
    doc.selection.add(object);
    assert!(doc.material_at(object, 0).is_none(), "it starts with none");

    new_material(&registry, &mut history, &mut doc, &ctx);
    let material = doc.material_at(object, 0).expect("it has one now");
    assert_eq!(material.name, "Material");
    // On the *mesh's* slot, which is what a face index points at and what a
    // linked copy shares. An object override would make it the material of
    // this one copy rather than of the thing being modelled.
    assert!(doc.mesh_slots(mesh).first().copied().flatten().is_some());
}

#[test]
fn undoing_takes_the_material_back_off() {
    let (registry, mut history, mut doc, ctx) = wired();
    let (_, object) = cube(&mut doc);
    doc.selection.add(object);
    new_material(&registry, &mut history, &mut doc, &ctx);
    assert!(history.undo(&mut doc), "there was nothing to undo");
    assert!(
        doc.material_at(object, 0).is_none(),
        "undo left the material assigned"
    );
}

#[test]
fn a_second_press_does_not_replace_the_material_that_is_there() {
    // **How the refusal arrives changed with the slot list.** It used to be a
    // failed poll: the operator did not apply at all once the object had a
    // material anywhere. Now it applies to a named slot, and `poll` cannot see
    // a parameter — so a filled slot is refused in `execute`, as a cancel.
    //
    // Which is the same answer to the user either way, and that is the part
    // worth holding: pressing New twice leaves one material, not two, and the
    // one it leaves is the one that was already there.
    let (registry, mut history, mut doc, ctx) = wired();
    let (_, object) = cube(&mut doc);
    doc.selection.add(object);
    new_material(&registry, &mut history, &mut doc, &ctx);
    let first = doc.material_id_at(object, 0).expect("one material");

    let depth = history.entries().len();
    new_material(&registry, &mut history, &mut doc, &ctx);
    assert_eq!(
        doc.material_id_at(object, 0),
        Some(first),
        "a second press replaced the material that was already there"
    );
    assert_eq!(
        doc.material_count(),
        1,
        "a material was left with nothing using it"
    );
    assert_eq!(
        history.entries().len(),
        depth,
        "a refusal left a step to undo"
    );
}

#[test]
fn a_lamp_is_refused_rather_than_given_a_material() {
    // Nothing to put one on: a light has no slots. The Material tab is not
    // offered for one either, so this is the operator agreeing with the panel
    // rather than a second opinion about it.
    let (registry, mut history, mut doc, ctx) = wired();
    let light = doc.add_light(kreate_scene::Light::of_kind(
        "Bulb",
        kreate_scene::LightKind::BULB,
    ));
    let object = doc.add_object(Object::new("Lamp", ObjectData::Light(light)));
    doc.selection.add(object);

    let depth = history.entries().len();
    new_material_refused(&registry, &mut history, &mut doc, &ctx);
    assert_eq!(doc.material_count(), 0, "a lamp was given a material");
    assert_eq!(
        history.entries().len(),
        depth,
        "a refusal left a step to undo"
    );
}

// --- more than one slot ----------------------------------------------------

fn run_op(
    registry: &OperatorRegistry,
    history: &mut History,
    doc: &mut Document,
    ctx: &Context,
    op: &str,
    slot: Option<u32>,
) -> bool {
    let mut params = PropertyMap::new();
    if let Some(slot) = slot {
        params.set("slot", PropertyValue::Int(slot as i64));
    }
    history.dispatch(registry, doc, ctx, op, &params).is_ok()
}

#[test]
fn a_slot_is_added_empty_and_the_new_button_fills_it() {
    // Blender's division, and the reason it is two operators: how many parts a
    // model has and what each is made of are two decisions. A `+` that also
    // made a material would give somebody who wanted three slots three
    // materials to delete.
    let (registry, mut history, mut doc, ctx) = wired();
    let (mesh, object) = cube(&mut doc);
    doc.selection.add(object);

    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.add_slot",
        None
    ));
    assert_eq!(doc.mesh_slots(mesh), &[None], "the slot arrived filled");
    assert_eq!(doc.material_count(), 0, "adding a slot made a material");

    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.new",
        Some(0)
    ));
    assert!(doc.material_at(object, 0).is_some());
}

#[test]
fn a_second_slot_gets_its_own_material() {
    // The whole point of the list. Two slots, two materials, and editing one
    // must not touch the other.
    let (registry, mut history, mut doc, ctx) = wired();
    let (mesh, object) = cube(&mut doc);
    doc.selection.add(object);
    for slot in 0..2 {
        assert!(run_op(
            &registry,
            &mut history,
            &mut doc,
            &ctx,
            "material.add_slot",
            None
        ));
        assert!(run_op(
            &registry,
            &mut history,
            &mut doc,
            &ctx,
            "material.new",
            Some(slot)
        ));
    }
    assert_eq!(doc.mesh_slots(mesh).len(), 2);
    let first = doc.material_id_at(object, 0).expect("slot 0");
    let second = doc.material_id_at(object, 1).expect("slot 1");
    assert_ne!(first, second, "both slots point at one material");

    // Editing slot one leaves slot zero alone.
    let mut params = PropertyMap::new();
    params.set("slot", PropertyValue::Int(1));
    params.set("color", PropertyValue::Vec3([1.0, 0.0, 0.0]));
    params.set("metallic", PropertyValue::Float(0.0));
    params.set("roughness", PropertyValue::Float(0.5));
    params.set("alpha", PropertyValue::Float(1.0));
    history
        .dispatch(
            &registry,
            &mut doc,
            &ctx,
            "material.set_properties",
            &params,
        )
        .expect("it ran");
    let red = doc.material(second).expect("still there").base_color;
    let untouched = doc.material(first).expect("still there").base_color;
    assert_ne!(red, untouched, "editing one slot changed the other");
}

#[test]
fn filling_a_slot_that_already_holds_a_material_is_refused() {
    // Reachable only from a script or a replayed step — the button is offered
    // on an empty slot alone. Silently replacing somebody's material is the
    // worse of the two answers.
    let (registry, mut history, mut doc, ctx) = wired();
    let (_, object) = cube(&mut doc);
    doc.selection.add(object);
    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.add_slot",
        None
    ));
    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.new",
        Some(0)
    ));
    let first = doc.material_id_at(object, 0);

    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.new",
        Some(0)
    ));
    assert_eq!(
        doc.material_id_at(object, 0),
        first,
        "the material was replaced"
    );
    assert_eq!(
        doc.material_count(),
        1,
        "a material was left with nothing using it"
    );
}

#[test]
fn removing_a_slot_keeps_the_faces_and_the_datablock() {
    // A face whose `material_index` is past the end resolves to the first
    // slot, the same place an unassigned face lands. Deleting geometry from a
    // material panel would be a surprise nobody could undo by re-adding the
    // slot — and the datablock may be in use by another object.
    let (registry, mut history, mut doc, ctx) = wired();
    let (mesh, object) = cube(&mut doc);
    doc.selection.add(object);
    for slot in 0..2 {
        assert!(run_op(
            &registry,
            &mut history,
            &mut doc,
            &ctx,
            "material.add_slot",
            None
        ));
        assert!(run_op(
            &registry,
            &mut history,
            &mut doc,
            &ctx,
            "material.new",
            Some(slot)
        ));
    }
    let faces = doc.mesh(mesh).expect("a mesh").num_faces();
    let second = doc.material_id_at(object, 1).expect("slot 1");

    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.remove_slot",
        Some(1)
    ));
    assert_eq!(doc.mesh_slots(mesh).len(), 1);
    assert_eq!(
        doc.mesh(mesh).expect("a mesh").num_faces(),
        faces,
        "faces were deleted"
    );
    assert!(
        doc.material(second).is_some(),
        "the datablock was deleted with the slot"
    );
}

#[test]
fn removing_a_slot_that_is_not_there_is_refused() {
    let (registry, mut history, mut doc, ctx) = wired();
    let (mesh, object) = cube(&mut doc);
    doc.selection.add(object);
    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.add_slot",
        None
    ));

    let depth = history.entries().len();
    run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.remove_slot",
        Some(7),
    );
    assert_eq!(doc.mesh_slots(mesh).len(), 1, "a slot went missing");
    assert_eq!(
        history.entries().len(),
        depth,
        "a refusal left a step to undo"
    );
}

#[test]
fn undoing_a_slot_removal_puts_the_material_back_where_it_was() {
    let (registry, mut history, mut doc, ctx) = wired();
    let (_, object) = cube(&mut doc);
    doc.selection.add(object);
    for slot in 0..2 {
        assert!(run_op(
            &registry,
            &mut history,
            &mut doc,
            &ctx,
            "material.add_slot",
            None
        ));
        assert!(run_op(
            &registry,
            &mut history,
            &mut doc,
            &ctx,
            "material.new",
            Some(slot)
        ));
    }
    let before: Vec<_> = (0..2).map(|s| doc.material_id_at(object, s)).collect();

    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.remove_slot",
        Some(0)
    ));
    assert!(history.undo(&mut doc), "there was nothing to undo");
    let after: Vec<_> = (0..2).map(|s| doc.material_id_at(object, s)).collect();
    assert_eq!(before, after, "undo did not restore the slot list");
}

#[test]
fn an_operator_naming_a_slot_that_is_empty_declines() {
    // The panel never asks for this — it shows the New button for an empty
    // slot — but a script can, and a texture assigned to nothing is worse than
    // a texture that did not arrive.
    let (registry, mut history, mut doc, ctx) = wired();
    let (_, object) = cube(&mut doc);
    doc.selection.add(object);
    assert!(run_op(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "material.add_slot",
        None
    ));

    let mut params = PropertyMap::new();
    params.set("slot", PropertyValue::Int(0));
    params.set("uid", PropertyValue::Text(String::new()));
    // Runs, and cancels: the slot is there, so `poll` passes, and `execute`
    // finds nothing in it.
    assert!(history
        .dispatch(&registry, &mut doc, &ctx, "material.set_image", &params)
        .is_ok());
    assert!(doc.material_at(object, 0).is_none());
}

#[test]
fn each_map_goes_in_its_own_slot_and_leaves_the_others() {
    // The `map` parameter. Base colour is the default, so every script written
    // before there were other maps still means what it meant.
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    let colour = an_image(&mut doc);
    let normal = an_image(&mut doc);
    let uid = |doc: &kreate_scene::Document, id| {
        doc.image_uid(id).expect("an identity").raw().to_string()
    };

    let (colour_uid, normal_uid) = (uid(&doc, colour), uid(&doc, normal));
    set_image(&registry, &mut history, &mut doc, &ctx, &colour_uid);
    let mut params = PropertyMap::new();
    params.set("map", PropertyValue::Enum(2));
    params.set("uid", PropertyValue::Text(normal_uid.clone()));
    history
        .dispatch(&registry, &mut doc, &ctx, "material.set_image", &params)
        .expect("the operator ran");

    let m = doc.material(material).unwrap();
    assert_eq!(
        m.base_color_image,
        Some(colour),
        "the normal map replaced the colour"
    );
    assert_eq!(m.normal_image, Some(normal));
    assert_eq!(m.metallic_roughness_image, None);

    // And the panel's read-back names the map it read.
    let read = kreate_ops::ops::object::material_image_params(
        &doc,
        m,
        0,
        kreate_scene::MaterialMap::Normal,
    );
    assert_eq!(read.map, 2);
    assert_eq!(read.uid, normal_uid);
}

/// A picture of one grey, `size` pixels across.
fn a_grey(doc: &mut Document, name: &str, size: u32, grey: u8) -> kreate_scene::document::ImageId {
    let pixels = [grey, grey, grey, 255].repeat((size * size) as usize);
    let space = kreate_scene::ColorSpace::Srgb;
    let image = kreate_io::image_import::image_from_rgba8(name, size, size, &pixels, space);
    doc.add_image(image.expect("an image"))
}

fn put(
    (registry, history, ctx): (&OperatorRegistry, &mut History, &Context),
    doc: &mut Document,
    map: &str,
    image: Option<kreate_scene::document::ImageId>,
) {
    let uid = image
        .and_then(|i| doc.image_uid(i))
        .map(|u| u.raw().to_string());
    let line = format!(
        "kreate.ops.material.set_image(map=\"{map}\", uid=\"{}\")",
        uid.unwrap_or_default()
    );
    for line in history.run_script(registry, doc, None, ctx, &line) {
        line.result.expect("the line ran");
    }
}

/// What the Material panel offers a picture for, the operator takes: an
/// occlusion map used to land on the emission, the last map it knew.
#[test]
fn every_map_the_panel_offers_lands_in_its_own_place() {
    for (index, map) in kreate_scene::MaterialMap::ALL.into_iter().enumerate() {
        let (registry, mut history, mut doc, ctx) = wired();
        let material = a_cube_with_a_material(&mut doc);
        let image = an_image(&mut doc);
        let uid = doc.image_uid(image).expect("an identity").raw().to_string();
        let mut params = PropertyMap::new();
        params.set("map", PropertyValue::Enum(index as u32));
        params.set("uid", PropertyValue::Text(uid));
        history
            .dispatch(&registry, &mut doc, &ctx, "material.set_image", &params)
            .expect("the operator ran");
        let m = doc.material(material).expect("the material");
        for other in kreate_scene::MaterialMap::ALL {
            let expected = (other == map).then_some(image);
            assert_eq!(m.map(other), expected, "{map:?} set, {other:?} read");
        }
        let space = doc.image(image).expect("the image").color_space;
        assert_eq!(space, map.color_space(), "{map:?} reads it as it is meant");
    }
}

/// A set of texture files has a picture for roughness and one for metal, and
/// a material one picture for both.
#[test]
fn pictures_of_roughness_and_of_metal_become_one_map() {
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    let rough = a_grey(&mut doc, "Rough", 4, 100);
    let metal = a_grey(&mut doc, "Metal", 8, 30);
    let packed = |doc: &Document| {
        let m = doc.material(material).expect("the material");
        let image = m.metallic_roughness_image.and_then(|i| doc.image(i));
        image.map(|image| {
            assert_eq!(image.color_space, kreate_scene::ColorSpace::Raw);
            let pixels = kreate_io::image_import::rgba8_of(image, image.color_space);
            assert!(pixels.chunks(4).all(|p| p == &pixels[..4]), "one grey each");
            ((image.width(), image.height()), pixels[..4].to_vec())
        })
    };
    let numbers = |doc: &Document| {
        let m = doc.material(material).expect("the material");
        (m.roughness, m.metallic)
    };
    let before = numbers(&doc);

    put(
        (&registry, &mut history, &ctx),
        &mut doc,
        "roughness",
        Some(rough),
    );
    assert_eq!(packed(&doc), Some(((4, 4), vec![255, 100, 255, 255])));
    assert_eq!(numbers(&doc), (1.0, before.1), "the picture says all of it");

    put(
        (&registry, &mut history, &ctx),
        &mut doc,
        "metallic",
        Some(metal),
    );
    assert_eq!(packed(&doc), Some(((8, 8), vec![255, 100, 30, 255])));
    assert_eq!(numbers(&doc), (1.0, 1.0));

    // One taken off leaves the other, and the last one the map.
    put((&registry, &mut history, &ctx), &mut doc, "roughness", None);
    assert_eq!(packed(&doc), Some(((8, 8), vec![255, 255, 30, 255])));
    put((&registry, &mut history, &ctx), &mut doc, "metallic", None);
    assert_eq!(packed(&doc), None);
}

/// Whether a picture is a colour or numbers says the slot it is put in: one
/// opened as a colour and used for a normal would lean every which way.
#[test]
fn a_picture_is_read_the_way_its_slot_reads() {
    use kreate_scene::ColorSpace::{Raw, Srgb};
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    let image = a_grey(&mut doc, "Both", 4, 128);
    let of = |doc: &Document, map| {
        let id = doc.material(material).and_then(|m| m.map(map));
        let id = id.expect("the map is there");
        (id, doc.image(id).expect("the image").color_space)
    };
    use kreate_scene::MaterialMap::{BaseColor, Normal, Occlusion};
    put(
        (&registry, &mut history, &ctx),
        &mut doc,
        "base_color",
        Some(image),
    );
    assert_eq!(of(&doc, BaseColor), (image, Srgb));

    // Shown as a colour already: that stays, and the normal has a copy.
    put(
        (&registry, &mut history, &ctx),
        &mut doc,
        "normal",
        Some(image),
    );
    let (copy, space) = of(&doc, Normal);
    assert_eq!((copy == image, space), (false, Raw));
    assert_eq!(of(&doc, BaseColor), (image, Srgb));
    let pixels = |id| doc.image(id).expect("the image");
    assert!(pixels(copy).shares_pixels(pixels(image)), "held once");

    // And one copy is enough for all that read it so.
    put(
        (&registry, &mut history, &ctx),
        &mut doc,
        "occlusion",
        Some(image),
    );
    assert_eq!(of(&doc, Occlusion), (copy, Raw));
}

#[test]
fn the_normal_strength_reads_back_as_it_was_set() {
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    let mut params = kreate_reflect::OpParams::to_map(&kreate_ops::ops::object::material_params(
        doc.material(material).unwrap(),
        0,
    ));
    params.set("normal_strength", PropertyValue::Float(0.25));
    history
        .dispatch(
            &registry,
            &mut doc,
            &ctx,
            "material.set_properties",
            &params,
        )
        .expect("ran");
    let m = doc.material(material).unwrap();
    assert_eq!(m.normal_strength, 0.25);
    assert_eq!(
        kreate_ops::ops::object::material_params(m, 0).normal_strength,
        0.25
    );
}

// --- materials with nodes ----------------------------------------------------

/// Runs a script whose every line is to work, and gives back what the last
/// of them had to say.
fn script(
    (registry, history, ctx): (&OperatorRegistry, &mut History, &Context),
    doc: &mut Document,
    source: &str,
) -> Option<String> {
    let _ = kreate_ops::report::take();
    let mut said = None;
    for line in source.lines() {
        for outcome in history.run_script(registry, doc, None, ctx, line) {
            let result = outcome.result.expect("the line ran");
            assert_eq!(result, kreate_ops::operator::OpResult::Finished, "{line}");
        }
        said = kreate_ops::report::take();
    }
    said
}

/// Oak is a pattern in a colour. Another colour is that pattern in it: the
/// number in the panel used to change and the wood on the screen not.
#[test]
fn a_library_material_keeps_its_pattern_in_another_colour() {
    use kreate_scene::material_library::has_own_finish;
    use kreate_scene::shader::NodeKind;
    let (registry, mut history, mut doc, ctx) = wired();
    let (_, object) = cube(&mut doc);
    doc.selection.add(object);
    script(
        (&registry, &mut history, &ctx),
        &mut doc,
        "kreate.ops.material.apply_physical(preset=\"oak\")",
    );
    let oak = |doc: &Document| doc.material_at(object, 0).expect("the oak").clone();
    let before = oak(&doc);
    assert!(has_own_finish(&before));

    let said = script(
        (&registry, &mut history, &ctx),
        &mut doc,
        "kreate.ops.material.set_properties(color=(0.2, 0.1, 0.05), roughness=0.8, coat=0.5)",
    );
    assert_eq!(said, None);
    let after = oak(&doc);
    assert!(has_own_finish(&after), "still as the library makes it");
    let graph = after.graph.as_ref().expect("its pattern");
    assert!(graph.incoming(0, 0).is_some(), "the colour is a pattern");
    let has = |colour: kreate_math::SceneRgb| {
        graph.nodes.iter().any(|n| match &n.kind {
            NodeKind::ColorRamp { stops, .. } => stops.iter().any(|(_, c)| *c == colour),
            _ => false,
        })
    };
    assert!(has(after.base_color) && !has(before.base_color));
    assert_eq!(after.surface_layers().coat, 0.5);
    assert_ne!(after.base_color, before.base_color);

    history.undo(&mut doc);
    assert_eq!(oak(&doc).graph, before.graph);
}

/// A picture chosen for one part of a library material takes that part over,
/// and the pattern keeps the rest.
#[test]
fn a_picture_goes_onto_a_library_material() {
    use kreate_scene::material_library::has_own_finish;
    let (registry, mut history, mut doc, ctx) = wired();
    let (_, object) = cube(&mut doc);
    doc.selection.add(object);
    script(
        (&registry, &mut history, &ctx),
        &mut doc,
        "kreate.ops.material.apply_physical(preset=\"oak\")",
    );
    let rough = a_grey(&mut doc, "Rough", 4, 100);
    let photo = a_grey(&mut doc, "Photo", 4, 180);
    let mut to = |doc: &mut Document, map, image| {
        put((&registry, &mut history, &ctx), doc, map, image);
        let oak = doc.material_at(object, 0).expect("the oak").clone();
        assert!(has_own_finish(&oak));
        let graph = oak.graph.clone().expect("its nodes");
        (oak, graph)
    };
    let (oak, graph) = to(&mut doc, "roughness", Some(rough));
    let read = graph.plain_input(2).expect("a picture");
    assert_eq!(read.image, oak.metallic_roughness_image);
    assert!(read.image.is_some());
    assert!(graph.incoming(0, 0).is_some() && graph.plain_input(0).is_none());

    // With the colour a picture too, nothing is left of the rings.
    let (_, graph) = to(&mut doc, "base_color", Some(photo));
    let read = graph.plain_input(0).expect("a picture");
    assert_eq!(read.image, Some(photo));
    let rings = |g: &kreate_scene::shader::ShaderGraph| g.nodes.iter().any(|n| n.name == "Rings");
    assert!(!rings(&graph));

    // Taken off, they are back.
    to(&mut doc, "base_color", None);
    let (_, graph) = to(&mut doc, "roughness", None);
    assert!(rings(&graph) && graph.images().is_empty());
}

/// What the panel and a script put on a material without nodes goes onto one
/// with them, in place of what fed that input and nothing else.
#[test]
fn pictures_and_numbers_go_onto_a_material_with_nodes() {
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    script(
        (&registry, &mut history, &ctx),
        &mut doc,
        "kreate.ops.material.use_nodes(enabled=True)",
    );
    for map in kreate_scene::MaterialMap::ALL {
        let image = a_grey(&mut doc, map.tag(), 4, 90);
        put(
            (&registry, &mut history, &ctx),
            &mut doc,
            map.tag(),
            Some(image),
        );
        let flat = doc.material(material).expect("the material").flat();
        assert_eq!(flat.beyond, Vec::<usize>::new(), "after {map:?}");
        assert_eq!(flat.material.map(map), Some(image));
    }
    script(
        (&registry, &mut history, &ctx),
        &mut doc,
        "kreate.ops.material.set_properties(color=(0.5, 0.25, 0), metallic=0.5, normal_strength=0.3)",
    );
    let m = doc.material(material).expect("the material");
    let flat = m.flat();
    assert_eq!(flat.beyond, Vec::<usize>::new());
    let asked = kreate_math::Srgb::new(0.5, 0.25, 0.0).as_reflectance();
    assert_eq!(flat.material.base_color, asked);
    assert_eq!(flat.material.metallic, 0.5);
    assert_eq!(flat.material.normal_strength, 0.3);
    for map in kreate_scene::MaterialMap::ALL {
        assert!(flat.material.map(map).is_some(), "{map:?} is still there");
    }
    // Two nodes for each picture that needs a hand, and none left lying about.
    let graph = m.graph.as_ref().expect("nodes");
    let mut tidy = graph.clone();
    tidy.drop_idle();
    assert_eq!(tidy.nodes.len(), graph.nodes.len());

    // Off again, each leaves its number.
    for map in kreate_scene::MaterialMap::ALL {
        put((&registry, &mut history, &ctx), &mut doc, map.tag(), None);
    }
    let graph = doc.material(material).unwrap().graph.clone().unwrap();
    assert_eq!((graph.nodes.len(), graph.links.len()), (1, 0));
}

/// What a new material starts as is nobody's choice: its grey darkened every
/// photograph put on it by a fifth, and its half of a roughness made every
/// map half as rough as it says. What somebody chose stays, and tints.
#[test]
fn a_picture_shows_as_it_is_until_a_colour_is_chosen() {
    let white = kreate_math::SceneRgb::new(1.0, 1.0, 1.0);
    for nodes in [false, true] {
        let (registry, mut history, mut doc, ctx) = wired();
        let (mesh, object) = cube(&mut doc);
        doc.selection.add(object);
        let material = doc.add_material(Material::default());
        doc.set_mesh_slots(mesh, vec![Some(material)]);
        let photo = a_grey(&mut doc, "Photo", 4, 180);
        let mut run = |doc: &mut Document, line: &str| {
            script((&registry, &mut history, &ctx), doc, line);
        };
        if nodes {
            run(&mut doc, "kreate.ops.material.use_nodes(enabled=True)");
        }
        let uid = doc.image_uid(photo).expect("an identity").raw();
        let on = format!("kreate.ops.material.set_image(uid=\"{uid}\")");
        let off = "kreate.ops.material.set_image(uid=\"\")";
        let of = |doc: &Document| doc.material(material).expect("one").flat().material;
        let new = of(&doc).base_color;
        run(&mut doc, &on);
        assert_eq!(of(&doc).base_color_image, Some(photo));
        assert_eq!(of(&doc).base_color, white, "nodes: {nodes}");
        // Off again, and it is what it was.
        run(&mut doc, off);
        assert_eq!(of(&doc).base_color, new, "nodes: {nodes}");

        // The panel sends every number with the one that was turned, and the
        // colour by way of a swatch: that is not choosing it.
        run(
            &mut doc,
            "kreate.ops.material.set_properties(roughness=0.3)",
        );
        run(&mut doc, &on);
        assert_eq!(of(&doc).base_color, white, "nodes: {nodes}");

        // A colour that was chosen tints, and outlives the picture.
        run(
            &mut doc,
            "kreate.ops.material.set_properties(color=(0.5, 0.25, 0))",
        );
        let chosen = of(&doc).base_color;
        run(&mut doc, off);
        run(&mut doc, &on);
        assert_eq!(of(&doc).base_color, chosen, "nodes: {nodes}");
    }
}

/// Oak under a photograph is the photograph, and oak again without it.
#[test]
fn a_library_material_gets_its_colour_back_when_the_picture_goes() {
    let (registry, mut history, mut doc, ctx) = wired();
    let (_, object) = cube(&mut doc);
    doc.selection.add(object);
    script(
        (&registry, &mut history, &ctx),
        &mut doc,
        "kreate.ops.material.apply_physical(preset=\"oak\")",
    );
    let photo = a_grey(&mut doc, "Photo", 4, 180);
    let oak = |doc: &Document| doc.material_at(object, 0).expect("the oak").clone();
    let before = oak(&doc);
    let to = (&registry, &mut history, &ctx);
    put(to, &mut doc, "base_color", Some(photo));
    let white = kreate_math::SceneRgb::new(1.0, 1.0, 1.0);
    assert_eq!(oak(&doc).base_color, white);
    put(
        (&registry, &mut history, &ctx),
        &mut doc,
        "base_color",
        None,
    );
    assert_eq!(oak(&doc).base_color, before.base_color);
    assert_eq!(oak(&doc).graph, before.graph);
}

/// A map of roughness and metal says all of both; one of the same number in
/// every channel is of roughness and makes nothing metal.
#[test]
fn a_packed_map_says_all_of_its_roughness_and_metal() {
    for (pixel, metal) in [([255, 100, 30, 255], 1.0), ([100, 100, 100, 255], 0.0)] {
        let (registry, mut history, mut doc, ctx) = wired();
        let material = a_cube_with_a_material(&mut doc);
        let pixels = pixel.repeat(16);
        let space = kreate_scene::ColorSpace::Raw;
        let image = kreate_io::image_import::image_from_rgba8("Map", 4, 4, &pixels, space);
        let image = doc.add_image(image.expect("an image"));
        let to = (&registry, &mut history, &ctx);
        put(to, &mut doc, "metallic_roughness", Some(image));
        let m = doc.material(material).expect("the material");
        assert_eq!((m.roughness, m.metallic), (1.0, metal), "{pixel:?}");
    }
}

/// A leaf drawn on a card is cut out of it at once: it was a solid square
/// until somebody found the number for it. A photograph is not, nor glass.
#[test]
fn a_leaf_on_a_card_is_cut_out_of_it() {
    let leaf: Vec<u8> = (0..64)
        .flat_map(|i| [40, 120, 30, if i % 8 < 4 { 255 } else { 0 }])
        .collect();
    let faint: Vec<u8> = (0..64)
        .flat_map(|i| [40, 120, 30, 60 + i as u8 * 2])
        .collect();
    for (pixels, line, clip) in [
        (&leaf, "", Some(0.5)),
        (
            &leaf,
            "kreate.ops.material.use_nodes(enabled=True)",
            Some(0.5),
        ),
        (&faint, "", None),
        (
            &leaf,
            "kreate.ops.material.set_properties(transmission=1)",
            None,
        ),
        (
            &leaf,
            "kreate.ops.material.set_properties(alpha_clip=0.2)",
            Some(0.2),
        ),
    ] {
        let (registry, mut history, mut doc, ctx) = wired();
        let material = a_cube_with_a_material(&mut doc);
        script((&registry, &mut history, &ctx), &mut doc, line);
        let space = kreate_scene::ColorSpace::Srgb;
        let image = kreate_io::image_import::image_from_rgba8("Leaf", 8, 8, pixels, space);
        let image = doc.add_image(image.expect("an image"));
        let to = (&registry, &mut history, &ctx);
        put(to, &mut doc, "base_color", Some(image));
        let m = doc.material(material).expect("the material");
        assert_eq!(m.flat().material.alpha_clip, clip, "after {line:?}");
        if let Some(graph) = &m.graph {
            let cut = graph.plain_input(5).expect("the leaf's own opacity");
            assert_eq!((cut.image, cut.channel), (Some(image), Some(3)));
        }
    }
}

/// A picture of what glows is on, and nothing glows: whoever put it there is
/// told what is missing.
#[test]
fn a_glow_map_at_no_strength_says_so() {
    let (registry, mut history, mut doc, ctx) = wired();
    a_cube_with_a_material(&mut doc);
    let lit = a_grey(&mut doc, "Lit", 4, 200);
    let uid = doc.image_uid(lit).expect("an identity").raw();
    let line = format!("kreate.ops.material.set_image(map=\"emission\", uid=\"{uid}\")");
    let mut run =
        |doc: &mut Document, line: &str| script((&registry, &mut history, &ctx), doc, line);
    let said = run(&mut doc, &line).expect("a word about the strength");
    assert!(said.contains("emission_strength"), "{said}");
    run(
        &mut doc,
        "kreate.ops.material.set_properties(emission_strength=300)",
    );
    assert_eq!(run(&mut doc, &line), None);
}

/// A colour some nodes make is theirs to change, and whoever asked for
/// another hears that; what no wire decides changes all the same.
#[test]
fn a_colour_that_comes_from_nodes_is_said_to() {
    let (registry, mut history, mut doc, ctx) = wired();
    let material = a_cube_with_a_material(&mut doc);
    script(
        (&registry, &mut history, &ctx),
        &mut doc,
        "kreate.ops.material.use_nodes(enabled=True)\n\
         kreate.ops.node.add(kind=\"checker\")\n\
         kreate.ops.node.link(from_node=1, from_socket=0, to_node=0, to_socket=0)",
    );
    let before = doc.material(material).unwrap().graph.clone().unwrap();
    let said = script(
        (&registry, &mut history, &ctx),
        &mut doc,
        "kreate.ops.material.set_properties(color=(0, 0, 1), metallic=1)",
    );
    let said = said.expect("a word about the colour");
    assert!(said.contains("colour comes from its nodes"), "{said}");
    let after = doc.material(material).unwrap().graph.clone().unwrap();
    assert_eq!(after.links, before.links);
    let kind = &after.nodes[after.output().unwrap()].kind;
    let kreate_scene::shader::NodeKind::Surface { metallic, .. } = kind else {
        panic!("the output is the surface");
    };
    assert_eq!(*metallic, 1.0);

    // Asked for something else, there is nothing to be said.
    let line = "kreate.ops.material.set_properties(roughness=0.2)";
    assert_eq!(
        script((&registry, &mut history, &ctx), &mut doc, line),
        None
    );
    // A picture takes the checks' place, in its own colours.
    let photo = a_grey(&mut doc, "Photo", 4, 180);
    put(
        (&registry, &mut history, &ctx),
        &mut doc,
        "base_color",
        Some(photo),
    );
    let flat = doc.material(material).unwrap().flat();
    let white = kreate_math::SceneRgb::new(1.0, 1.0, 1.0);
    assert_eq!(
        (flat.material.base_color_image, flat.material.base_color),
        (Some(photo), white)
    );
    let graph = doc.material(material).unwrap().graph.clone().unwrap();
    assert!(!graph.nodes.iter().any(|n| n.kind.tag() == "checker"));
}
