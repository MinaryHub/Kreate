//! The tracer's shaders: what each was built for, who shares it, and building
//! one while the window goes on.
//!
//! A scene's materials are code, so a scene's kinds of material have a shader
//! of their own, and a device's compiler takes seconds over one. So:
//!
//! - it is built once for a device, whichever view asked first: a window's
//!   views, the camera's and a finished render's draw the same scene;
//! - it is built without what the scene has none of ([`Uses`]): the way
//!   through glass, a varnish, smoke. Code no ray reaches still costs every
//!   ray — the registers it would need, and the branches round it — and a room
//!   with none of them is traced in half the time without, by a shader built
//!   in a third of it;
//! - one built for more than a scene has will do for it, so a kind of
//!   material taken away, or brought back, waits for nothing — nor does the
//!   next of a library's that is tried on ([`PtTrials`]);
//! - it can be built on a thread of its own, the view showing the rasterised
//!   picture until it is ready.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};

use super::{Means, PtMaterials, PtShape, PtSurface, PtTrials};

/// What a scene may ask of the tracer beyond opaque standard surfaces under
/// lamps, glowing things and a sky. Each is a constant of the shader's
/// (`PT_COAT` and so on), and what is not asked for is left out of it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Uses(u32);

impl Uses {
    pub const NONE: Uses = Uses(0);
    /// Light passes through: glass, and what it does to the light inside it.
    pub const GLASS: Uses = Uses(1);
    /// Glass smooth enough to bend a lamp's light into a bright patch.
    pub const CAUSTICS: Uses = Uses(1 << 1);
    pub const COAT: Uses = Uses(1 << 2);
    pub const SHEEN: Uses = Uses(1 << 3);
    /// A stretched highlight: brushed metal.
    pub const ANISOTROPY: Uses = Uses(1 << 4);
    /// A thin film's colours.
    pub const IRIDESCENCE: Uses = Uses(1 << 5);
    /// Light that scatters below the surface.
    pub const SUBSURFACE: Uses = Uses(1 << 6);
    pub const BEVEL: Uses = Uses(1 << 7);
    /// Baked gases: smoke and flame.
    pub const SMOKE: Uses = Uses(1 << 8);
    /// The floor under a product shot.
    pub const FLOOR: Uses = Uses(1 << 9);
    pub const SHADOW_CATCHER: Uses = Uses(1 << 10);
    /// A lamp that lights some things and not others, or in whose light some
    /// throw no shadow.
    pub const LINKS: Uses = Uses(1 << 11);
    /// A picture in a lamp's beam or on its panel.
    pub const PICTURES: Uses = Uses(1 << 12);
    /// Fog in the air, for the light to be seen in.
    pub const FOG: Uses = Uses(1 << 13);
    /// Each lamp's light kept apart: see [`super::PathTracer::channels`].
    pub const MIXER: Uses = Uses(1 << 14);
    pub const ALL: Uses = Uses((1 << 15) - 1);

    /// Each, and what the shader calls it.
    const NAMES: [(Uses, &'static str); 15] = [
        (Uses::GLASS, "PT_GLASS"),
        (Uses::CAUSTICS, "PT_CAUSTICS"),
        (Uses::COAT, "PT_COAT"),
        (Uses::SHEEN, "PT_SHEEN"),
        (Uses::ANISOTROPY, "PT_ANISOTROPY"),
        (Uses::IRIDESCENCE, "PT_IRIDESCENCE"),
        (Uses::SUBSURFACE, "PT_SUBSURFACE"),
        (Uses::BEVEL, "PT_BEVEL"),
        (Uses::SMOKE, "PT_SMOKE"),
        (Uses::FLOOR, "PT_FLOOR"),
        (Uses::SHADOW_CATCHER, "PT_SHADOW_CATCHER"),
        (Uses::LINKS, "PT_LINKS"),
        (Uses::PICTURES, "PT_PICTURES"),
        (Uses::FOG, "PT_FOG"),
        (Uses::MIXER, "PT_MIXER"),
    ];

    /// These, and `other` as well when `on`.
    pub fn with(self, other: Uses, on: bool) -> Uses {
        Uses(self.0 | if on { other.0 } else { 0 })
    }

    pub fn contains(self, other: Uses) -> bool {
        self.0 & other.0 == other.0
    }

    /// What surfaces like these ask of the shader.
    pub fn of(surfaces: &[PtSurface]) -> Uses {
        surfaces
            .iter()
            .fold(Uses::NONE, |all, s| all.with(s.asks(), true))
    }

    /// What is in both.
    pub(super) fn only(self, other: Uses) -> Uses {
        Uses(self.0 & other.0)
    }

    /// What is in these and not in `other`.
    fn beyond(self, other: Uses) -> Uses {
        Uses(self.0 & !other.0)
    }

    /// The shader's constants for it.
    pub(super) fn constants(self) -> String {
        Self::NAMES
            .iter()
            .map(|(one, name)| format!("const {name}: bool = {};\n", self.contains(*one)))
            .collect()
    }
}

/// Anything: whoever does not say what they have may have all of it.
impl Default for Uses {
    fn default() -> Self {
        Uses::ALL
    }
}

impl std::fmt::Debug for Uses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let named: Vec<&str> = Self::NAMES
            .iter()
            .filter(|(one, _)| self.contains(*one))
            .map(|(_, name)| &name[3..])
            .collect();
        write!(
            f,
            "{}",
            if named.is_empty() {
                "nothing".into()
            } else {
                named.join(" ")
            }
        )
    }
}

/// What a shader is built from.
#[derive(Clone, Debug, Default)]
pub(super) struct Recipe {
    pub means: Means,
    pub declarations: String,
    /// The kinds of material, each once, in the order of their names: the
    /// same kinds are the same shader, however the scene lists them.
    pub shapes: Vec<PtShape>,
    pub uses: Uses,
}

/// The kinds of material, each once and in the order of their names.
fn in_order(mut shapes: Vec<PtShape>) -> Vec<PtShape> {
    shapes.sort_by(|a, b| a.name.cmp(&b.name));
    shapes.dedup_by(|a, b| a.name == b.name);
    shapes
}

impl Recipe {
    pub fn new(materials: &PtMaterials<'_>, uses: Uses, means: Means) -> Self {
        Self {
            means,
            declarations: materials.declarations.to_string(),
            shapes: in_order(materials.shapes.to_vec()),
            uses,
        }
    }

    /// This, and every one of `trials` with it.
    pub fn and(&self, trials: &PtTrials<'_>) -> Recipe {
        Recipe {
            shapes: in_order([&self.shapes, trials.shapes].concat()),
            uses: self.uses.with(trials.uses, true),
            ..self.clone()
        }
    }

    /// Whether this is the scene that was `before` with one of `trials` put
    /// on something: a kind of material more, or no kind more but glass, say,
    /// where there was none. Not a scene of which nothing was known: that one
    /// was opened, and nobody has chosen anything yet.
    pub fn tries(&self, before: &Recipe, trials: &PtTrials<'_>) -> bool {
        let mut new = self.shapes.iter().filter(|s| before.arm(&s.name).is_none());
        let asked = self.uses.beyond(before.uses);
        let one_of_them = match (new.next(), new.next()) {
            (None, _) => asked != Uses::NONE && trials.uses.contains(asked),
            (Some(one), None) => trials.shapes.iter().any(|t| t.name == one.name),
            _ => false,
        };
        one_of_them && !before.shapes.is_empty()
    }

    /// Whether a shader built from this can draw what `needed` asks for.
    pub fn covers(&self, needed: &Recipe) -> bool {
        self.means == needed.means
            && self.uses.contains(needed.uses)
            && needed.shapes.iter().all(|s| self.arm(&s.name).is_some())
    }

    /// Whether it is just that, with nothing in it that is not asked for.
    pub fn matches(&self, needed: &Recipe) -> bool {
        self.shapes.len() == needed.shapes.len() && self.uses == needed.uses && self.covers(needed)
    }

    /// How much more there is in it than in a plain one: what to choose
    /// between two that cover by.
    fn weight(&self) -> usize {
        self.shapes.len() + 4 * self.uses.0.count_ones() as usize
    }

    /// Which of the shader's materials is the one called `name`.
    pub fn arm(&self, name: &str) -> Option<u32> {
        self.shapes
            .binary_search_by(|s| s.name.as_str().cmp(name))
            .ok()
            .map(|i| i as u32)
    }
}

enum State {
    Building,
    Ready(wgpu::ComputePipeline),
    Failed(String),
    /// Nobody wanted it any more by the time its turn came.
    Dropped,
}

/// A shader for a device, built or being built.
pub(super) struct Program {
    pub recipe: Recipe,
    device: wgpu::Device,
    state: Mutex<State>,
    done: Condvar,
}

/// What came of waiting for a program, or of asking whether it is ready.
pub(super) enum Outcome {
    Building,
    Ready(wgpu::ComputePipeline),
    Failed(String),
}

/// The state of a lock whose holder panicked is still whole here: nothing is
/// left half written.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Program {
    fn outcome(state: &State) -> Outcome {
        match state {
            State::Building => Outcome::Building,
            State::Ready(p) => Outcome::Ready(p.clone()),
            State::Failed(why) => Outcome::Failed(why.clone()),
            State::Dropped => Outcome::Failed("it was no longer wanted".into()),
        }
    }

    pub fn now(&self) -> Outcome {
        Self::outcome(&lock(&self.state))
    }

    pub fn wait(&self) -> Outcome {
        let mut state = lock(&self.state);
        while matches!(*state, State::Building) {
            state = self
                .done
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        Self::outcome(&state)
    }

    fn finish(&self, state: State) {
        *lock(&self.state) = state;
        self.done.notify_all();
    }

    /// On this device, and built or on its way.
    fn usable(&self, device: &wgpu::Device) -> bool {
        self.device == *device && !matches!(*lock(&self.state), State::Failed(_) | State::Dropped)
    }
}

/// Every program anyone still holds, on any device.
static PROGRAMS: Mutex<Vec<Weak<Program>>> = Mutex::new(Vec::new());

/// The last few asked for, held so that a render's shader outlives the render
/// and an undo finds the one from before. As many as [`keep`] says.
static KEPT: Mutex<(usize, Vec<Arc<Program>>)> = Mutex::new((0, Vec::new()));

/// How many of the shaders last asked for are held on to, whoever has let
/// them go. None until this is called: a program holds its device, and one
/// made for a test is to go when the test does.
pub fn keep(count: usize) {
    let dropped: Vec<_> = {
        let mut kept = lock(&KEPT);
        kept.0 = count;
        let over = kept.1.len().saturating_sub(count);
        kept.1.drain(..over).collect()
    };
    drop(dropped);
}

fn remember(program: &Arc<Program>) {
    let dropped: Vec<_> = {
        let mut kept = lock(&KEPT);
        kept.1.retain(|p| !Arc::ptr_eq(p, program));
        kept.1.push(program.clone());
        let over = kept.1.len().saturating_sub(kept.0);
        kept.1.drain(..over).collect()
    };
    drop(dropped);
}

/// How many shaders are built at once. A build is one thread's work from end
/// to end; two, so that a finished render's does not stand behind one a
/// dragged slider asked for.
const AT_ONCE: usize = 2;
static TURNS: Mutex<usize> = Mutex::new(0);
static TURN: Condvar = Condvar::new();

/// A program there already is that can draw what `recipe` asks for, built, and
/// the one with the least in it that is not asked for.
pub(super) fn at_hand(device: &wgpu::Device, recipe: &Recipe) -> Option<Arc<Program>> {
    let all: Vec<_> = lock(&PROGRAMS).iter().filter_map(Weak::upgrade).collect();
    let found = all
        .into_iter()
        .filter(|p| p.usable(device) && p.recipe.covers(recipe))
        .filter(|p| matches!(p.now(), Outcome::Ready(_)))
        .min_by_key(|p| p.recipe.weight())?;
    remember(&found);
    Some(found)
}

/// The program for `recipe` and nothing more: the one there is, or a new one
/// — built before this returns, or `aside`, on a thread of its own.
pub(super) fn request(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    recipe: Recipe,
    aside: bool,
) -> Arc<Program> {
    let program = {
        let mut all = lock(&PROGRAMS);
        all.retain(|p| p.strong_count() > 0);
        let found = all
            .iter()
            .filter_map(Weak::upgrade)
            .find(|p| p.usable(device) && p.recipe.matches(&recipe));
        if let Some(found) = found {
            drop(all);
            remember(&found);
            if !aside {
                let _ = found.wait();
            }
            return found;
        }
        let program = Arc::new(Program {
            recipe,
            device: device.clone(),
            state: Mutex::new(State::Building),
            done: Condvar::new(),
        });
        all.push(Arc::downgrade(&program));
        program
    };
    remember(&program);
    let layout = layout.clone();
    if !aside {
        program.finish(build(&program, &layout));
        return program;
    }
    let work = {
        let program = program.clone();
        move || {
            {
                let mut turns = lock(&TURNS);
                while *turns >= AT_ONCE {
                    turns = TURN.wait(turns).unwrap_or_else(PoisonError::into_inner);
                }
                *turns += 1;
            }
            // Held by this thread and by what is remembered, and by nobody
            // who means to draw with it: the scene has moved on.
            let held = lock(&KEPT).1.iter().any(|p| Arc::ptr_eq(p, &program));
            let state = if Arc::strong_count(&program) > 1 + usize::from(held) {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(&program, &layout)))
                    .unwrap_or_else(|_| State::Failed("the compiler stopped".into()))
            } else {
                State::Dropped
            };
            program.finish(state);
            *lock(&TURNS) -= 1;
            TURN.notify_one();
        }
    };
    // A compiler walks deep trees: more stack than a thread is given.
    let started = std::thread::Builder::new()
        .name("tracer shader".into())
        .stack_size(16 << 20)
        .spawn(work);
    if let Err(e) = started {
        program.finish(State::Failed(format!("no thread to build it on: {e}")));
    }
    program
}

fn build(program: &Program, layout: &wgpu::PipelineLayout) -> State {
    let started = std::time::Instant::now();
    let device = &program.device;
    let source = super::source(&program.recipe);
    // Only this thread's errors: see `wgpu::ErrorScopeGuard`.
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let invalid = device.push_error_scope(wgpu::ErrorFilter::Validation);
    // SAFETY: what is given up is the checks a device puts around every index
    // and loop of a shader it does not trust, which cost this one a quarter
    // of its speed. It is this crate's own, and what it asks of them it does
    // itself: every loop counts to a fixed end or halves a range (`pt_main`'s
    // by its bounces and crossings), every index into a buffer comes from the
    // scene `lay_out` made or is held under a count passed with it, and a ray
    // query is initialised, stepped and read in that order (`pt_trace`). The
    // materials' code is the shader compiler's, which writes no loop but the
    // patterns' — sixteen octaves, a cell's neighbours, a bump's three heights
    // — and no index but its own constants'.
    #[allow(unsafe_code)]
    let module = unsafe {
        device.create_shader_module_trusted(
            wgpu::ShaderModuleDescriptor {
                label: Some("path trace"),
                source: wgpu::ShaderSource::Wgsl(source.as_str().into()),
            },
            wgpu::ShaderRuntimeChecks::unchecked(),
        )
    };
    let parsed = started.elapsed();
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("path trace"),
        layout: Some(layout),
        module: &module,
        entry_point: Some("pt_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let error = pollster::block_on(invalid.pop()).or(pollster::block_on(internal.pop()));
    if let Some(e) = error {
        tracing::error!("the path tracer's shader could not be built: {e}");
        return State::Failed(e.to_string());
    }
    tracing::info!(
        "the path tracer's shader for {} kinds of material and {:?}: {} KB, read in {:.2} s, built in {:.2} s",
        program.recipe.shapes.len(),
        program.recipe.uses,
        source.len() / 1024,
        parsed.as_secs_f32(),
        (started.elapsed() - parsed).as_secs_f32()
    );
    State::Ready(pipeline)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(names: &[&str], ray_queries: bool) -> Recipe {
        let shapes: Vec<PtShape> = names
            .iter()
            .map(|n| PtShape {
                name: n.to_string(),
                code: format!("// {n}"),
            })
            .collect();
        Recipe::new(
            &PtMaterials {
                shapes: &shapes,
                ..Default::default()
            },
            Uses::NONE,
            Means {
                ray_queries,
                ..Default::default()
            },
        )
    }

    /// The order the scene lists its kinds in, and one listed twice, make no
    /// other shader; more kinds than are needed do as well, fewer do not, and
    /// neither does the other way of tracing.
    #[test]
    fn a_shader_serves_every_scene_it_has_the_kinds_for() {
        let built = recipe(&["c", "a", "b", "a"], true);
        assert_eq!(built.shapes.len(), 3);
        assert_eq!(built.arm("a"), Some(0));
        assert_eq!(built.arm("c"), Some(2));
        assert_eq!(built.arm("d"), None);
        assert!(built.covers(&recipe(&["b", "a", "c"], true)));
        assert!(built.covers(&recipe(&["b"], true)));
        assert!(built.covers(&recipe(&[], true)));
        assert!(!built.covers(&recipe(&["b", "d"], true)));
        assert!(!built.covers(&recipe(&["b"], false)));
        let mut numbered = recipe(&["b"], true);
        numbered.means.pictures_by_number = true;
        assert!(!built.covers(&numbered));
        assert!(built.matches(&recipe(&["b", "a", "c"], true)));
        assert!(!built.matches(&recipe(&["b"], true)), "more than is asked");
    }

    /// What a scene has must be in the shader; what it has not may be, and
    /// the one without is the lighter.
    #[test]
    fn a_shader_serves_a_scene_that_uses_no_more_than_it_was_built_for() {
        let glass = Recipe {
            uses: Uses::GLASS.with(Uses::COAT, true),
            ..recipe(&["a"], true)
        };
        let plain = recipe(&["a"], true);
        assert!(glass.covers(&plain) && !glass.matches(&plain));
        assert!(!plain.covers(&glass));
        assert!(plain.weight() < glass.weight());
        assert_eq!(Uses::NONE.with(Uses::GLASS, false), Uses::NONE);
        assert_eq!(Uses::default(), Uses::ALL);
        assert_eq!(format!("{:?}", glass.uses), "GLASS COAT");
        assert_eq!(format!("{:?}", Uses::NONE), "nothing");
        // Every one of them has a constant of its own, on or off.
        let constants = glass.uses.constants();
        assert_eq!(constants.lines().count(), Uses::NAMES.len());
        assert!(constants.contains("const PT_GLASS: bool = true;"));
        assert!(constants.contains("const PT_SMOKE: bool = false;"));
        let all = Uses::NAMES
            .iter()
            .fold(Uses::NONE, |u, (one, _)| u.with(*one, true));
        assert_eq!(all, Uses::ALL);
    }

    /// One of a library's put on is told from a scene opened, and from a
    /// material somebody made; the shader for them all serves whichever of
    /// them comes next.
    #[test]
    fn trying_a_material_on_asks_for_all_there_are_to_try() {
        let library = recipe(&["oak", "marble", "plain"], true);
        let trials = PtTrials {
            shapes: &library.shapes,
            uses: Uses::GLASS.with(Uses::COAT, true),
        };
        let nothing = Recipe::default();
        let plain = recipe(&["plain", "own"], true);
        let oak = recipe(&["plain", "own", "oak"], true);
        let glass = Recipe {
            uses: Uses::GLASS,
            ..plain.clone()
        };
        assert!(oak.tries(&plain, &trials), "a kind more");
        assert!(glass.tries(&plain, &trials), "glass where there was none");
        assert!(!oak.tries(&nothing, &trials), "a scene opened");
        assert!(!plain.tries(&oak, &trials), "one taken off");
        assert!(!oak.tries(&oak, &trials), "the same scene");
        assert!(!oak.tries(&recipe(&["plain"], true), &trials), "two more");
        let made = recipe(&["plain", "own", "made"], true);
        assert!(!made.tries(&plain, &trials), "not one of the library's");
        let smoke = Recipe {
            uses: Uses::SMOKE,
            ..plain.clone()
        };
        assert!(!smoke.tries(&plain, &trials), "nor is smoke");

        let all = oak.and(&trials);
        assert_eq!(all.shapes.len(), 4, "each once");
        assert!(all.covers(&oak) && all.covers(&plain) && all.covers(&glass));
        assert!(all.covers(&recipe(&["own", "marble"], true)));
        assert!(!all.covers(&made));
    }
}
