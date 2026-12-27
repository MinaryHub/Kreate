//! A cloth worked out elsewhere than on the processor's cores: on a graphics
//! card, which this crate knows nothing of. The program that has one gives it
//! with [`install`], and a bake asks it for each cloth whether it takes that
//! one on. A cloth that is not taken, or that comes back undone, is worked
//! out here.

use std::sync::OnceLock;

use kreate_math::DVec3;

use super::ClothSim;
use crate::physics::collide::Collider;

/// What can take cloths on.
pub trait Engine: Send + Sync {
    /// Takes `cloth` on as it is now, or leaves it.
    fn take(&self, cloth: &ClothSim) -> Option<Box<dyn Taken>>;
}

/// Where the vertices of a cloth are, in the order it has them in, and how
/// fast they go.
pub type State = (Vec<DVec3>, Vec<DVec3>);

/// A cloth that was taken on.
pub trait Taken: Send + Sync {
    /// Goes on for a frame from where it was left. Nothing when it could not:
    /// it is not asked again, and the frame is worked out here.
    fn frame(&mut self, cloth: &ClothSim, frame: &Frame) -> Option<State>;
}

/// A frame of a cloth.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    pub seconds: f64,
    pub steps: u32,
    /// Of each step.
    pub parts: u32,
    pub gravity: DVec3,
    /// What it lies on, about to go where it is headed.
    pub colliders: &'a [&'a Collider],
}

static ENGINE: OnceLock<Box<dyn Engine>> = OnceLock::new();

/// Gives the bakes of this program `engine`. The first one given stays.
pub fn install(engine: Box<dyn Engine>) {
    let _ = ENGINE.set(engine);
}

/// What was given, if anything was.
pub fn engine() -> Option<&'static dyn Engine> {
    ENGINE.get().map(|e| &**e)
}

/// The one that took a cloth on. A copy of the cloth is not taken.
#[derive(Default)]
pub(super) struct Away(pub Option<Box<dyn Taken>>);

impl Clone for Away {
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl std::fmt::Debug for Away {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Away({})", self.0.is_some())
    }
}
