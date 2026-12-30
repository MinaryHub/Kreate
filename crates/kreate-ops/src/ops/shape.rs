//! Shape key operators: adding, removing, naming, turning up, and the trade
//! in and out of edit mode that lets edit mode edit a key.
//!
//! All on the active object. A key's offsets are a layer on the mesh and its
//! name and value are on the object — see `kreate_scene::shape`.

use kreate_scene::document::ObjectId;
use kreate_scene::shape::{self, ShapeKey};
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::property::PropertyMap;
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddKey>();
    registry.register::<RemoveKey>();
    registry.register::<SetKey>();
    registry.register::<SetActiveKey>();
    registry.register::<EditKey>();
}

/// The active object, when it is a mesh.
fn target(doc: &Document) -> Option<ObjectId> {
    let id = doc.selection.active?;
    doc.object(id)?.mesh()?;
    Some(id)
}

fn has_mesh(_ctx: &Context, doc: &Document) -> bool {
    target(doc).is_some()
}

/// Where keys are added, removed and chosen: with whole objects, and while
/// sculpting, where one expression is left for the next. Not in edit mode,
/// whose session holds the mesh as the key made it.
fn may_choose(ctx: &Context, doc: &Document) -> bool {
    use crate::mode::ActsOn;
    has_mesh(ctx, doc) && matches!(ctx.mode.acts_on(), ActsOn::Objects | ActsOn::Sculpt)
}

/// The key traded into `id`'s mesh, if one is, given back its layer. A key
/// whose layer has gone — the mesh was made anew — has nothing to be given
/// back, and is only let go.
fn put_away(d: &mut Document, id: ObjectId) {
    let Some(o) = d.object(id) else {
        return;
    };
    let (Some(key), mesh) = (o.editing_shape.clone(), o.mesh()) else {
        return;
    };
    if let Some(m) = mesh.and_then(|mesh| d.mesh_mut(mesh)) {
        shape::trade_out(m, &key);
    }
    if let Some(o) = d.object_mut(id) {
        o.editing_shape = None;
    }
}

/// The active key's shape into `id`'s mesh. `false` when no key is active, or
/// one is in it already.
fn take_up(d: &mut Document, id: ObjectId) -> bool {
    let Some(o) = d.object(id) else {
        return false;
    };
    let (Some(key), None, Some(mesh)) = (o.active_shape.clone(), &o.editing_shape, o.mesh()) else {
        return false;
    };
    if !d.mesh_mut(mesh).is_some_and(|m| shape::trade_in(m, &key)) {
        return false;
    }
    if let Some(o) = d.object_mut(id) {
        o.editing_shape = Some(key);
    }
    true
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AddKeyParams {
    /// The new key's name; empty for "Key 1", "Key 2"…
    pub name: String,
    /// Start from the shape the keys make now, rather than from the basis.
    pub from_mix: bool,
}

/// Adds a shape key and makes it the active one — Blender's `+`.
pub struct AddKey;

impl Operator for AddKey {
    type Params = AddKeyParams;
    fn id() -> &'static str {
        "object.shape_key_add"
    }
    fn label() -> &'static str {
        "Add Shape Key"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        may_choose(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let o = doc.document().object(id).expect("target");
        let taken: Vec<String> = o.shape_keys.iter().map(|k| k.name.clone()).collect();
        let name = if params.name.trim().is_empty() {
            (1..)
                .map(|i| format!("Key {i}"))
                .find(|n| !taken.contains(n))
                .expect("names run out after integers")
        } else if taken.contains(&params.name) {
            (1..)
                .map(|i| format!("{}.{i:03}", params.name))
                .find(|n| !taken.contains(n))
                .expect("names")
        } else {
            params.name.clone()
        };
        let mix = if params.from_mix {
            o.shape_keys.clone()
        } else {
            Vec::new()
        };
        let mesh = o.mesh().expect("target");
        let d = doc.document_mut();
        put_away(d, id);
        let Some(m) = d.mesh_mut(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        shape::add_layer(m, &name, &mix);
        let o = d.object_mut(id).expect("target");
        o.shape_keys.push(ShapeKey {
            name: name.clone(),
            value: 0.0,
        });
        o.active_shape = Some(name);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct KeyNameParams {
    /// The key, by name; empty for the basis.
    pub name: String,
}

/// Removes a shape key and its offsets.
pub struct RemoveKey;

impl Operator for RemoveKey {
    type Params = KeyNameParams;
    fn id() -> &'static str {
        "object.shape_key_remove"
    }
    fn label() -> &'static str {
        "Remove Shape Key"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        may_choose(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let o = doc.document().object(id).expect("target");
        if !o.shape_keys.iter().any(|k| k.name == params.name) {
            return Ok(OpResult::Cancelled);
        }
        let mesh = o.mesh().expect("target");
        let d = doc.document_mut();
        put_away(d, id);
        if let Some(m) = d.mesh_mut(mesh) {
            m.attributes_mut().remove(&shape::layer(&params.name));
        }
        let o = d.object_mut(id).expect("target");
        o.shape_keys.retain(|k| k.name != params.name);
        if o.active_shape.as_deref() == Some(params.name.as_str()) {
            o.active_shape = o.shape_keys.last().map(|k| k.name.clone());
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetKeyParams {
    pub name: String,
    /// How far the key is turned up.
    #[param(min = 0.0, max = 1.0, step = 0.01)]
    pub value: f64,
    /// A new name; empty to keep it.
    pub new_name: String,
    #[param(hidden)]
    pub autokey: bool,
    #[param(hidden)]
    pub key_frame: f64,
}

/// Turns a key up or down, or renames it.
pub struct SetKey;

impl Operator for SetKey {
    type Params = SetKeyParams;
    fn id() -> &'static str {
        "object.shape_key_set"
    }
    fn label() -> &'static str {
        "Set Shape Key"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, given: &PropertyMap) -> Option<Self::Params> {
        let name = given.get("name")?.as_text()?;
        let o = doc.object(target(doc)?)?;
        let key = o.shape_keys.iter().find(|k| k.name == name)?;
        Some(SetKeyParams {
            name: key.name.clone(),
            value: key.value as f64,
            ..Default::default()
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let o = doc.document().object(id).expect("target");
        let Some(key) = o.shape_keys.iter().find(|k| k.name == params.name).cloned() else {
            return Ok(OpResult::Cancelled);
        };
        let value = params.value.clamp(0.0, 1.0) as f32;
        let new = params.new_name.trim();
        let rename = !new.is_empty() && new != params.name;
        if !rename && key.value == value {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        let o = d.object_mut(id).expect("target");
        if let Some(k) = o.shape_keys.iter_mut().find(|k| k.name == params.name) {
            k.value = value;
        }
        // Everywhere at once: a name left behind in a curve or a driver is
        // an animation that quietly stops.
        if rename && !d.rename_shape_key(id, &params.name, new) {
            return Err(OpError::Failed(format!(
                "a shape key called {new:?} is already there"
            )));
        }
        if params.autokey && params.key_frame.is_finite() && key.value != value {
            let name = if rename { new } else { &params.name };
            super::anim::key_shape(d, id, name, params.key_frame);
        }
        Ok(OpResult::Finished)
    }
}

/// Makes a key the one shown and edited; empty for the basis.
pub struct SetActiveKey;

impl Operator for SetActiveKey {
    type Params = KeyNameParams;
    fn id() -> &'static str {
        "object.shape_key_set_active"
    }
    fn label() -> &'static str {
        "Set Active Shape Key"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        may_choose(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let o = doc.document().object(id).expect("target");
        let wanted = (!params.name.is_empty()).then(|| params.name.clone());
        if wanted
            .as_ref()
            .is_some_and(|n| !o.shape_keys.iter().any(|k| &k.name == n))
            || o.active_shape == wanted
        {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        put_away(d, id);
        d.object_mut(id).expect("target").active_shape = wanted;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct EditKeyParams {
    /// In: the active key's shape into the mesh for edit mode. Out: back.
    pub enter: bool,
}

/// The trade that lets edit mode edit a shape key. Run by the application on
/// the way into and out of edit mode, as a step of its own so that undo
/// across the mode change finds the mesh as it was. Sculpting needs none: see
/// `kreate_scene::stance`.
pub struct EditKey;

impl Operator for EditKey {
    type Params = EditKeyParams;
    fn id() -> &'static str {
        "object.shape_key_edit"
    }
    fn label() -> &'static str {
        "Edit Shape Key"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = target(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let d = doc.document();
        if params.enter {
            let o = d.object(id).expect("target");
            let nothing = o.active_shape.is_none() || o.editing_shape.is_some();
            if nothing || !take_up(doc.document_mut(), id) {
                return Ok(OpResult::Cancelled);
            }
            return Ok(OpResult::Finished);
        }
        // Every key there is in a mesh, and not the active object's alone:
        // another may have been made active since.
        let held: Vec<ObjectId> = d
            .objects()
            .filter(|(_, o)| o.editing_shape.is_some())
            .map(|(id, _)| id)
            .collect();
        if held.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        for id in held {
            put_away(doc.document_mut(), id);
        }
        Ok(OpResult::Finished)
    }
}
