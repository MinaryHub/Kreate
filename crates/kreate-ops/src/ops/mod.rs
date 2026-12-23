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
pub mod collection;
pub mod curve;
pub mod datum;
pub mod design;
pub mod draft;
pub mod driver;
pub mod edges_sketch;
pub mod engineering;
pub mod feature;
pub mod geo;
pub mod marker;
pub mod mech;
pub mod mesh;
pub mod modifier;
pub mod node;
pub mod object;
pub mod origin;
pub mod paint;
pub mod physics;
pub mod pose;
pub mod render;
pub mod robot;
pub mod sculpt;
pub mod shape;
pub mod sketch;
pub mod sketch_draw;
pub mod sketch_face;
pub mod sketch_trim;
pub mod text;
pub mod texture;
pub mod uv;

/// Registers every built-in operator.
pub fn register_builtin(registry: &mut crate::operator::OperatorRegistry) {
    anim::register(registry);
    arch::register(registry);
    armature::register(registry);
    bake::register(registry);
    collection::register(registry);
    driver::register(registry);
    engineering::register(registry);
    geo::register(registry);
    marker::register(registry);
    mech::register(registry);
    mesh::register(registry);
    modifier::register(registry);
    node::register(registry);
    object::register(registry);
    origin::register(registry);
    design::register(registry);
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
    text::register(registry);
    texture::register(registry);
    uv::register(registry);
}
