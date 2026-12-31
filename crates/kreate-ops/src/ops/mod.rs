//! The built-in operators.
//!
//! Each module registers its own operators, and [`register_builtin`] is the one
//! call an application makes. An add-on registers into the same registry with the
//! same trait, so a third-party operator is indistinguishable from a built-in one
//! — which is the point of the design rather than a nice side effect.

pub mod anim;
pub mod arch;
pub mod armature;
pub mod bake;
pub mod bone_look;
mod bone_turns;
pub mod building;
pub mod collection;
pub mod configure;
pub mod curve;
pub mod datum;
pub mod design;
pub mod draft;
pub mod driver;
pub mod edges_sketch;
pub mod engineering;
pub mod feature;
pub mod geo;
pub mod hairstyle;
pub mod human;
pub mod human_params;
pub mod keys_copy;
pub mod keys_set;
pub mod lighting;
pub mod look_at;
pub mod marker;
pub mod material;
pub mod mech;
pub mod mesh;
pub mod modifier;
pub mod motion;
pub mod node;
pub mod object;
pub mod origin;
pub mod paint;
pub mod parts;
pub mod physics;
pub mod pose;
pub mod pose_copy;
pub mod pose_library;
pub mod reference;
pub mod render;
pub mod robot;
pub mod sculpt;
pub mod shape;
pub mod sheet;
pub mod sketch;
pub mod sketch_draw;
pub mod sketch_face;
pub mod sketch_trim;
pub mod sound;
pub mod spring;
pub mod sun;
pub mod text;
pub mod texture;
pub mod tween;
pub mod uv;
pub mod walls;

/// The object that `what` names: by its uid in decimal, as the outliner and
/// the history write it, or by its name, as a script does.
pub(crate) fn object_asked(
    doc: &kreate_scene::Document,
    what: &str,
) -> Result<kreate_scene::ObjectId, crate::operator::OpError> {
    let what = what.trim();
    let by_uid = || doc.object_by_uid(kreate_scene::Uid::from_raw(what.parse().ok()?));
    let named = || doc.objects().find(|(_, o)| o.name == what);
    by_uid()
        .or_else(|| named().map(|(id, _)| id))
        .ok_or_else(|| nobody("object", what, doc.objects().map(|(_, o)| o.name.as_str())))
}

/// The image that `what` names, in the same two ways.
pub(crate) fn image_asked(
    doc: &kreate_scene::Document,
    what: &str,
) -> Result<kreate_scene::document::ImageId, crate::operator::OpError> {
    let what = what.trim();
    let by_uid = || doc.image_by_uid(kreate_scene::Uid::from_raw(what.parse().ok()?));
    let named = || doc.images().find(|(_, i)| i.name == what);
    by_uid()
        .or_else(|| named().map(|(id, _)| id))
        .ok_or_else(|| nobody("image", what, doc.images().map(|(_, i)| i.name.as_str())))
}

/// The bone that `name` names, whichever way its letters are written.
pub(crate) fn bone_asked(
    armature: &kreate_scene::armature::Armature,
    name: &str,
) -> Result<usize, crate::operator::OpError> {
    let name = name.trim();
    let bones = || armature.bones.iter().map(|b| b.name.as_str());
    let mut alike = bones().enumerate();
    let mut alike = alike.by_ref().filter(|(_, b)| b.eq_ignore_ascii_case(name));
    match (armature.bone_index(name), alike.next(), alike.next()) {
        (Some(it), ..) | (_, Some((it, _)), None) => Ok(it),
        _ => {
            let near = crate::script::did_you_mean(name, bones());
            let mut there: Vec<&str> = bones().take(60).collect();
            if armature.bones.len() > there.len() {
                there.push("...");
            }
            Err(crate::operator::OpError::Failed(format!(
                "no bone called {name:?}{near}; the bones are {}",
                there.join(", ")
            )))
        }
    }
}

fn nobody<'a>(
    kind: &str,
    what: &str,
    there: impl Iterator<Item = &'a str>,
) -> crate::operator::OpError {
    let near = crate::script::did_you_mean(what, there);
    crate::operator::OpError::Failed(format!(
        "no {kind} called {what:?}{near} (a name, or a uid)"
    ))
}

/// Registers every built-in operator.
pub fn register_builtin(registry: &mut crate::operator::OperatorRegistry) {
    anim::register(registry);
    arch::register(registry);
    building::register(registry);
    pose_copy::register(registry);
    pose_library::register(registry);
    bone_look::register(registry);
    bone_turns::register(registry);
    keys_copy::register(registry);
    sound::register(registry);
    reference::register(registry);
    spring::register(registry);
    tween::register(registry);
    sun::register(registry);
    walls::register(registry);
    armature::register(registry);
    bake::register(registry);
    collection::register(registry);
    driver::register(registry);
    engineering::register(registry);
    geo::register(registry);
    hairstyle::register(registry);
    human::register(registry);
    keys_set::register(registry);
    lighting::register(registry);
    look_at::register(registry);
    marker::register(registry);
    material::register(registry);
    mech::register(registry);
    parts::register(registry);
    mesh::register(registry);
    modifier::register(registry);
    motion::register(registry);
    node::register(registry);
    object::register(registry);
    origin::register(registry);
    design::register(registry);
    configure::register(registry);
    sketch::register(registry);
    sketch_draw::register(registry);
    draft::register(registry);
    registry.register::<sketch_trim::Trim>();
    registry.register::<edges_sketch::EdgesToSketch>();
    curve::register(registry);
    datum::register(registry);
    feature::register(registry);
    render::register(registry);
    robot::register(registry);
    paint::register(registry);
    physics::register(registry);
    pose::register(registry);
    sculpt::register(registry);
    shape::register(registry);
    sheet::register(registry);
    text::register(registry);
    texture::register(registry);
    uv::register(registry);
}
