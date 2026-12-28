//! Large cloths of a bake on the graphics card: `kreate-scene` has the cloth
//! and `kreate-render` the card, and neither knows the other.
//!
//! A cloth the card does not take, or that it leaves half way, is worked out
//! on the processor as any other is: see `physics::cloth::away`.

use std::sync::{Arc, OnceLock};

use kreate_math::Vec3;
use kreate_render::cloth::{
    ClothCrease, ClothEngine, ClothFrame, ClothInput, ClothLayers, ClothOnCard, ClothRib,
    ClothRows, ClothSolid, ClothThread, ClothTree, Coloured,
};
use kreate_scene::physics::cloth::away::{Engine, Frame, State, Taken};
use kreate_scene::physics::cloth::{layers::Layers, ClothSim, Rows};
use kreate_scene::physics::collide::{self, Collider};

/// A cloth of fewer vertices is done as soon on the processor.
const FEWEST: usize = 10_000;

/// One that is kept off itself is more work, and worth it with so many times
/// fewer.
const LAYERED: usize = 3;

/// A graphics card that is a part of the processor has to have so many times
/// as much to do to be worth it.
const SLOWER: usize = 4;

/// How many of the steps `f32` counts in, out where the cloth's edge is, a
/// vertex has to fall in a part of a step at the least: a vertex that is to
/// go by less than one stays where it is.
const FINE: f64 = 16.0;

/// The graphics card, looked for when a cloth first asks for it.
#[derive(Default)]
pub struct Card {
    engine: OnceLock<Option<Arc<ClothEngine>>>,
    fewest: usize,
}

/// Lets the bakes of this program use the graphics card. `KREATE_GPU_CLOTH=0`
/// keeps them off it.
pub fn install() {
    if std::env::var("KREATE_GPU_CLOTH").map_or(true, |v| v != "0") {
        kreate_scene::physics::cloth::away::install(Box::new(Card::for_more_than(FEWEST)));
    }
}

impl Card {
    /// For cloths of so many vertices and more.
    pub fn for_more_than(fewest: usize) -> Self {
        Self {
            engine: OnceLock::new(),
            fewest,
        }
    }

    fn engine(&self) -> Option<&Arc<ClothEngine>> {
        let found = self.engine.get_or_init(|| {
            let engine = ClothEngine::new()?;
            tracing::info!("cloth is baked on {}", engine.name());
            Some(Arc::new(engine))
        });
        found.as_ref()
    }
}

/// A cloth the card has.
struct Held {
    card: ClothOnCard,
    /// What it lies on, as the card has it, while that stands still.
    laid: Option<Vec<Vec<Vec3>>>,
}

impl Engine for Card {
    fn take(&self, cloth: &ClothSim) -> Option<Box<dyn Taken>> {
        let vertices = cloth.weave().order.len();
        let work = vertices * cloth.layers().map_or(1, |_| LAYERED);
        if work < self.fewest {
            return None;
        }
        let engine = self.engine()?;
        let slow = !engine.is_discrete() && work < self.fewest * SLOWER;
        if slow || engine.has_failed() {
            return None;
        }
        let card = ClothOnCard::new(engine, &input_of(cloth))?;
        Some(Box::new(Held { card, laid: None }))
    }
}

impl Taken for Held {
    fn frame(&mut self, cloth: &ClothSim, frame: &Frame) -> Option<State> {
        let part = frame.seconds / f64::from(frame.steps * frame.parts);
        let rounding = self.card.reach() * f64::from(f32::EPSILON) * 0.5;
        if 9.81 * part * part < FINE * rounding {
            tracing::info!("the steps of a cloth are too fine for the graphics card");
            return None;
        }
        let laid = still(frame.colliders);
        let same = laid.is_some() && laid == self.laid;
        let solids = (!same).then(|| solids_of(frame.colliders));
        let solids: Option<Vec<ClothSolid>> = solids
            .as_ref()
            .map(|all| all.iter().map(Swept::solid).collect());
        let done = self.card.frame(&ClothFrame {
            seconds: frame.seconds,
            steps: frame.steps,
            parts: frame.parts,
            gravity: frame.gravity,
            pins: Some(cloth.pins()),
            solids: solids.as_deref(),
        });
        self.laid = laid;
        done.map_err(|e| tracing::warn!("a cloth goes on on the processor: {e}"))
            .ok()
    }
}

/// Where all of `colliders` are, if none is on its way.
fn still(colliders: &[&Collider]) -> Option<Vec<Vec<Vec3>>> {
    let at = |c: &&Collider| {
        let (from, to) = c.path();
        std::ptr::eq(from, to).then(|| from.to_vec())
    };
    colliders.iter().map(at).collect()
}

/// A collider, with the tree of all it goes through.
struct Swept<'a> {
    of: &'a Collider,
    nodes: Vec<(kreate_math::Aabb, u32, u32)>,
    order: Vec<u32>,
}

fn solids_of<'a>(colliders: &[&'a Collider]) -> Vec<Swept<'a>> {
    let one = |c: &&'a Collider| {
        let tree = c.swept();
        Swept {
            of: c,
            nodes: tree.flat_nodes(),
            order: tree.order().to_vec(),
        }
    };
    // One with no triangle is not there.
    let there = colliders.iter().filter(|c| !c.tris().is_empty());
    there.map(one).collect()
}

impl Swept<'_> {
    fn solid(&self) -> ClothSolid<'_> {
        let (from, to) = self.of.path();
        ClothSolid {
            from,
            to,
            tris: self.of.tris(),
            nodes: &self.nodes,
            order: &self.order,
            gap: self.of.gap(),
            grip: collide::grip(f64::from(self.of.friction)) as f32,
            stride: self.of.stride_to(1.0) as f32,
        }
    }
}

fn input_of(cloth: &ClothSim) -> ClothInput {
    let weave = cloth.weave();
    let (points, speeds) = cloth.state();
    fn rows<T: Copy, U>(of: &Rows<T>, to: impl Fn(T) -> U) -> ClothRows<U> {
        ClothRows {
            start: of.start.clone(),
            items: of.items.iter().map(|i| to(*i)).collect(),
        }
    }
    let threads = weave.threads.iter().map(|t| ClothThread {
        ends: t.ends,
        length: t.length as f32,
        give: t.give as f32,
        pulls_only: t.push <= 0.0,
    });
    let ribs = weave.ribs.iter().map(|r| ClothRib {
        ends: r.ends,
        along: r.along as f32,
        bent: r.bent as f32,
        give: r.give as f32,
    });
    let creases = weave.creases.iter().map(|c| ClothCrease {
        ends: c.ends,
        weights: c.weights.map(|w| w as f32),
        bent: c.bent as f32,
        stiffness: c.stiffness as f32,
    });
    ClothInput {
        points,
        speeds,
        light: weave.light.iter().map(|w| *w as f32).collect(),
        threads: Coloured {
            things: threads.collect(),
            at_once: weave.colours.clone(),
            left: weave.odd.clone(),
        },
        ribs: Coloured {
            things: ribs.collect(),
            at_once: weave.ribs_at_once.clone(),
            left: weave.ribs_left.clone(),
        },
        folds: rows(&weave.folds, |(j, q)| (j, q as f32)),
        tethers: rows(&weave.tethers, |t| (t.pin, t.length as f32)),
        tris: weave.tris.clone(),
        faces: rows(&weave.faces, |f| f),
        creases: creases.collect(),
        creased: rows(&weave.creased, |c| c),
        damping: cloth.damping(),
        layers: cloth.layers().map(layers_of),
    }
}

fn layers_of(layers: &Layers) -> ClothLayers {
    let (gap, reach) = layers.gap();
    let (off, rest) = layers.corners();
    let [faces, lines] = layers.trees().map(|tree| ClothTree {
        nodes: tree.flat_nodes(),
        order: tree.order().to_vec(),
    });
    ClothLayers {
        gap: gap as f32,
        reach,
        edges: layers.edges().collect(),
        off: off.to_vec(),
        rest: rest.to_vec(),
        faces,
        lines,
    }
}

#[cfg(test)]
mod tests;
