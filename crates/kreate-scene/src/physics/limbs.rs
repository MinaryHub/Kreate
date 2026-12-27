//! Things with joints: a robot, a crane, a door on its hinge — parts that move
//! only as the joints between them let them.
//!
//! # The method
//!
//! What is worked out is the joints' own angles and slides, not where each
//! part is: a hinge has one number, and a part on a hinge cannot come off it
//! because there is no number that would say so. Each step makes the matrix
//! that says how heavy every joint is to move and how moving one moves the
//! others (the composite rigid body algorithm), and what gravity and the
//! motion so far do to each (recursive Newton–Euler), both in Featherstone's
//! way, with every vector in the world's axes about one point.
//!
//! # The motors
//!
//! A joint's motor is a spring and a damper to where the joint is meant to
//! be, taken at the end of the step rather than its beginning, so it can be as
//! stiff as an industrial arm's without shaking. It carries the machine's own
//! weight as well, where it stands on something fixed. Where a motor is not strong
//! enough — its effort, as a robot's description gives it — it pushes with
//! all it has and no more. That, the joints' limits and their dry friction
//! are solved in turn with the contacts, see [`super::rigid`].
//!
//! # What it does not hold
//!
//! The joints make a tree. A loop — a four-bar linkage — is not one.

use kreate_math::{DMat3, DQuat, DVec3};

/// A place and a turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub pos: DVec3,
    pub rot: DQuat,
}

impl Frame {
    pub const IDENTITY: Self = Self {
        pos: DVec3::ZERO,
        rot: DQuat::IDENTITY,
    };

    pub fn new(pos: DVec3, rot: DQuat) -> Self {
        Self { pos, rot }
    }

    /// Of an affine transform: its size let go.
    pub fn of(world: kreate_math::DAffine3) -> Self {
        let (_, rot, pos) = world.to_scale_rotation_translation();
        Self {
            pos,
            rot: rot.normalize(),
        }
    }

    pub fn point(&self, p: DVec3) -> DVec3 {
        self.pos + self.rot * p
    }

    /// `other`, given in this frame, in what this frame is given in.
    pub fn then(&self, other: &Frame) -> Frame {
        Frame {
            pos: self.point(other.pos),
            rot: (self.rot * other.rot).normalize(),
        }
    }

    pub fn inverse(&self) -> Frame {
        let rot = self.rot.inverse();
        Frame {
            pos: rot * -self.pos,
            rot,
        }
    }
}

/// One way a joint moves, and what holds it back.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Way {
    /// Held between these: radians, or metres.
    pub lower: Option<f64>,
    pub upper: Option<f64>,
    /// The most its motor pushes, N·m or N; `None` for as much as it takes.
    pub effort: Option<f64>,
    /// The fastest its motor goes, rad/s or m/s.
    pub speed: Option<f64>,
    /// N·m·s/rad or N·s/m.
    pub damping: f64,
    /// N·m or N.
    pub friction: f64,
}

/// How a joint turns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    No,
    /// About its Z.
    About(Way),
    /// Every way, as a ball in a socket.
    Every(Way),
}

/// One joint's way of moving that another's follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Follow {
    /// The limb whose joint is followed, by its first way of moving.
    pub limb: usize,
    pub multiplier: f64,
    pub offset: f64,
}

/// A part, and the joint it hangs from.
#[derive(Clone, Debug)]
pub struct Limb {
    /// The limb it hangs from: one before it. `None` for the first.
    pub parent: Option<usize>,
    /// The joint at rest, in the parent's frame — the first limb's, in the
    /// base's.
    pub at: Frame,
    /// The ways it slides, along unit axes of the joint at rest.
    pub slides: Vec<(DVec3, Way)>,
    pub turn: Turn,
    /// Whether a motor takes it where it is aimed; free to swing otherwise.
    pub motor: bool,
    pub follow: Option<Follow>,
    /// Kilograms.
    pub mass: f64,
    /// The centre of mass, and the inertia about it, in the limb's frame.
    pub centre: DVec3,
    pub inertia: DMat3,
    /// How far from its joint its own shape reaches.
    pub reach: f64,
}

impl Limb {
    /// A part fixed to what it hangs from, weighing nothing yet.
    pub fn new(parent: Option<usize>, at: Frame) -> Self {
        Self {
            parent,
            at,
            slides: Vec::new(),
            turn: Turn::No,
            motor: false,
            follow: None,
            mass: 0.0,
            centre: DVec3::ZERO,
            inertia: DMat3::ZERO,
            reach: 0.0,
        }
    }
}

/// Where a joint stands: its slides, its turn about Z, or — for a ball — its
/// turn every way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stand {
    pub slides: [f64; 3],
    pub angle: f64,
    pub ball: DQuat,
}

impl Default for Stand {
    fn default() -> Self {
        Self {
            slides: [0.0; 3],
            angle: 0.0,
            ball: DQuat::IDENTITY,
        }
    }
}

/// A motion of the whole of space, or a push on it: the turning part, and the
/// moving part at the point everything is taken about.
#[derive(Clone, Copy, Debug, Default)]
struct Twist {
    w: DVec3,
    v: DVec3,
}

impl Twist {
    fn times(self, k: f64) -> Self {
        Self {
            w: self.w * k,
            v: self.v * k,
        }
    }

    fn plus(self, o: Self) -> Self {
        Self {
            w: self.w + o.w,
            v: self.v + o.v,
        }
    }

    /// How a motion fixed in something moving as `self` changes.
    fn carries(self, s: Self) -> Self {
        Self {
            w: self.w.cross(s.w),
            v: self.w.cross(s.v) + self.v.cross(s.w),
        }
    }

    /// The same for a push: the turning part in `w`, the push in `v`.
    fn carries_push(self, f: Self) -> Self {
        Self {
            w: self.w.cross(f.w) + self.v.cross(f.v),
            v: self.w.cross(f.v),
        }
    }

    fn dot(self, o: Self) -> f64 {
        self.w.dot(o.w) + self.v.dot(o.v)
    }
}

/// A mass and how it lies about the point everything is taken about.
#[derive(Clone, Copy, Debug)]
struct Weight {
    mass: f64,
    /// Mass times centre.
    first: DVec3,
    second: DMat3,
}

impl Weight {
    const NONE: Self = Self {
        mass: 0.0,
        first: DVec3::ZERO,
        second: DMat3::ZERO,
    };

    fn plus(self, o: Self) -> Self {
        Self {
            mass: self.mass + o.mass,
            first: self.first + o.first,
            second: self.second + o.second,
        }
    }

    /// The push it takes to give it `a`.
    fn times(self, a: Twist) -> Twist {
        Twist {
            w: self.second * a.w + self.first.cross(a.v),
            v: a.v * self.mass - self.first.cross(a.w),
        }
    }
}

/// `m (c·c 1 − c cᵀ)`: what a mass at `c` adds to an inertia.
fn point_inertia(mass: f64, c: DVec3) -> DMat3 {
    let along = DMat3::from_cols(c * c.x, c * c.y, c * c.z);
    (DMat3::from_diagonal(DVec3::splat(c.length_squared())) - along) * mass
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Slide(usize),
    Angle,
    Ball(usize),
}

/// One number of the machine's: a joint's angle, a slide, one of a ball's
/// three.
#[derive(Clone, Debug)]
struct Slot {
    limb: usize,
    part: Part,
    way: Way,
    motor: bool,
    /// The number solved for, and what this one is of it.
    of: usize,
    times: f64,
    /// Which way it moves things, this step.
    moves: Twist,
    /// What held it in the step before, as a push a second.
    held: f64,
    /// Whether its motor was doing all it could.
    spent: bool,
    /// What its motor pushes this step: `a − b · speed`.
    push: (f64, f64),
}

/// What holds a joint, being solved: its limits, its friction, and its motor
/// if that is doing all it can — all at once, since each changes what the
/// others have to do.
#[derive(Clone, Copy, Debug)]
struct Hold {
    slot: usize,
    /// The speeds that take it to its limits in this step.
    lowest: f64,
    highest: f64,
    friction: f64,
    /// The motor pushes `a − b · speed`, and no more than `most`. Nought when
    /// it is strong enough, and reckoned with from the start.
    a: f64,
    b: f64,
    most: f64,
    /// All of it together.
    held: f64,
}

impl Hold {
    fn motor(&self, speed: f64) -> f64 {
        (self.a - self.b * speed).clamp(-self.most, self.most)
    }

    /// The speed the joint has with its motor on: `free` without, and `k`
    /// faster for a push of one.
    fn runs(&self, free: f64, k: f64) -> f64 {
        let speed = (free + k * self.a) / (1.0 + k * self.b);
        let push = self.a - self.b * speed;
        if push.abs() <= self.most {
            speed
        } else {
            free + k * self.most.copysign(push)
        }
    }

    /// The push that holds the joint, given how it goes with none.
    fn solve(&self, free: f64, k: f64) -> f64 {
        // At rest, if friction can keep it there.
        let stay = -free / k - self.motor(0.0);
        let (speed, held) = if stay.abs() <= self.friction {
            (0.0, -free / k)
        } else {
            let rub = self.friction.copysign(stay);
            let speed = self.runs(free + k * rub, k);
            (speed, self.motor(speed) + rub)
        };
        if speed < self.lowest || speed > self.highest {
            return (speed.max(self.lowest).min(self.highest) - free) / k;
        }
        held
    }
}

/// How the machine's motors are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motors {
    /// How fast they answer, in cycles a second.
    pub stiffness: f64,
}

impl Default for Motors {
    fn default() -> Self {
        Self { stiffness: 10.0 }
    }
}

/// A tree of limbs, moving.
#[derive(Clone, Debug)]
pub struct Machine {
    limbs: Vec<Limb>,
    slots: Vec<Slot>,
    /// How many numbers are solved for.
    n: usize,
    pub motors: Motors,
    /// What the first limb hangs from, and how that moves.
    base: Frame,
    base_moves: Twist,
    base_did: Twist,
    base_to: Frame,
    stands: Vec<Stand>,
    /// Where the motors are holding, and how fast that moves.
    aims: Vec<Stand>,
    aim_rate: Vec<([f64; 3], f64, DVec3)>,
    /// How fast each solved number changes, and did when the step began.
    speeds: Vec<f64>,
    were: Vec<f64>,
    /// The momentum it had at the end of the last step, if nothing holds it.
    had: Option<Twist>,
    places: Vec<Frame>,
    twists: Vec<Twist>,
    /// What everything is taken about.
    about: DVec3,
    /// What each solved number's push does to every one's speed.
    answer: Vec<f64>,
    holds: Vec<Hold>,
    /// What a motor is made strong enough for, whatever it carries.
    least: Vec<f64>,
    /// Which limbs hit which, by their two numbers: none until told.
    hits: Vec<bool>,
}

fn turned(by: DVec3, q: DQuat) -> DQuat {
    (DQuat::from_scaled_axis(by) * q).normalize()
}

/// The shortest turn from `from` to `to`, as an axis times an angle.
fn shortest(from: DQuat, to: DQuat) -> DVec3 {
    let mut q = to * from.inverse();
    if q.w < 0.0 {
        q = -q;
    }
    q.normalize().to_scaled_axis()
}

/// `a` as an angle in (−π, π].
fn around(a: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    a - tau * (a / tau).round()
}

impl Machine {
    /// A machine standing as `stands` says, on a base at `base`: held there,
    /// unless the first limb has ways of its own to move.
    pub fn new(mut limbs: Vec<Limb>, stands: Vec<Stand>, base: Frame, motors: Motors) -> Self {
        // A limb that weighs nothing with nothing under it that does could not
        // be moved by a push: a gram, a centimetre across.
        let mut carries: Vec<f64> = limbs.iter().map(|l| l.mass.max(0.0)).collect();
        for l in (1..limbs.len()).rev() {
            if let Some(p) = limbs[l].parent {
                carries[p] += carries[l];
            }
        }
        for (l, limb) in limbs.iter_mut().enumerate() {
            limb.mass = limb.mass.max(0.0);
            if carries[l] <= 0.0 {
                limb.mass = 1e-3;
            }
            // One with no size said is a few millimetres across. One with a
            // size keeps it to eight figures: a thin rod turns about its own
            // length as easily as it does.
            let i = &limb.inertia;
            let size = i.x_axis.x + i.y_axis.y + i.z_axis.z;
            let least = limb.mass * if size < limb.mass * 1e-6 { 1e-5 } else { 1e-8 };
            limb.inertia += DMat3::from_diagonal(DVec3::splat(least));
        }
        let mut slots: Vec<Slot> = Vec::new();
        let mut first: Vec<Option<usize>> = Vec::with_capacity(limbs.len());
        for (i, limb) in limbs.iter().enumerate() {
            let start = slots.len();
            let mut add = |part: Part, way: Way| {
                slots.push(Slot {
                    limb: i,
                    part,
                    way,
                    motor: limb.motor && limb.follow.is_none(),
                    of: 0,
                    times: 1.0,
                    moves: Twist::default(),
                    held: 0.0,
                    spent: false,
                    push: (0.0, 0.0),
                })
            };
            // The turn first where it is the way that is followed and limited
            // first; the order says nothing else.
            match limb.turn {
                Turn::No => {}
                Turn::About(way) => add(Part::Angle, way),
                Turn::Every(way) => {
                    for k in 0..3 {
                        add(Part::Ball(k), way);
                    }
                }
            }
            for (k, (_, way)) in limb.slides.iter().enumerate().take(3) {
                add(Part::Slide(k), *way);
            }
            first.push((slots.len() > start).then_some(start));
        }
        // Who follows whom, to the end of the line; a ring follows nobody.
        let mut n = 0;
        let lead = |s: usize| -> Option<(usize, f64)> {
            let (mut at, mut times) = (s, 1.0);
            for _ in 0..=limbs.len() {
                let limb = slots[at].limb;
                let follow = limbs[limb].follow.filter(|_| first[limb] == Some(at));
                let next = follow.and_then(|f| Some((first.get(f.limb).copied()??, f.multiplier)));
                match next {
                    Some((leader, by)) => (at, times) = (leader, times * by),
                    None => return Some((at, times)),
                }
            }
            None
        };
        let leads: Vec<(usize, f64)> = (0..slots.len())
            .map(|s| lead(s).unwrap_or((s, 1.0)))
            .collect();
        let mut number = vec![usize::MAX; slots.len()];
        for (s, (leader, _)) in leads.iter().enumerate() {
            if *leader == s {
                number[s] = n;
                n += 1;
            }
        }
        for (s, (leader, times)) in leads.iter().enumerate() {
            slots[s].of = number[*leader];
            slots[s].times = *times;
        }
        let count = limbs.len();
        let mut machine = Self {
            aims: stands.clone(),
            aim_rate: vec![([0.0; 3], 0.0, DVec3::ZERO); count],
            stands,
            slots,
            n,
            motors,
            base,
            base_moves: Twist::default(),
            base_did: Twist::default(),
            base_to: base,
            speeds: vec![0.0; n],
            were: vec![0.0; n],
            had: None,
            places: vec![base; count],
            twists: vec![Twist::default(); count],
            about: base.pos,
            answer: Vec::new(),
            holds: Vec::new(),
            least: Vec::new(),
            hits: vec![false; count * count],
            limbs,
        };
        machine.keep_in_step();
        machine.look();
        // The motors' own strength: a fifth of the whole machine at the end of
        // what the joint moves, so that a gripper's finger, which weighs
        // nothing, still grips.
        let whole: f64 = machine.limbs.iter().map(|l| l.mass).sum();
        let mut far = vec![0.0f64; count];
        for (l, limb) in machine.limbs.iter().enumerate() {
            let mut at = Some(l);
            while let Some(a) = at {
                let d = machine.places[a].pos.distance(machine.places[l].pos) + limb.reach;
                far[a] = far[a].max(d);
                at = machine.limbs[a].parent;
            }
        }
        machine.least = machine
            .slots
            .iter()
            .map(|s| match s.part {
                Part::Slide(_) => whole * 0.2,
                _ => whole * 0.2 * far[s.limb] * far[s.limb],
            })
            .collect();
        machine
    }

    pub fn len(&self) -> usize {
        self.limbs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.limbs.is_empty()
    }

    pub fn limb(&self, l: usize) -> &Limb {
        &self.limbs[l]
    }

    /// Where a limb is now.
    pub fn place(&self, l: usize) -> Frame {
        self.places[l]
    }

    /// Where its joint stands now.
    pub fn stand(&self, l: usize) -> Stand {
        self.stands[l]
    }

    /// What it hangs from, now.
    pub fn base(&self) -> Frame {
        self.base
    }

    /// Whether anything can move a limb: a joint of its own, or of one it
    /// hangs from.
    pub fn is_moved(&self, l: usize) -> bool {
        let mut at = Some(l);
        while let Some(a) = at {
            if self.slots.iter().any(|s| s.limb == a) {
                return true;
            }
            at = self.limbs[a].parent;
        }
        false
    }

    /// How fast a limb moves: at `p`, and turning.
    pub fn speed_at(&self, l: usize, p: DVec3) -> (DVec3, DVec3) {
        let t = self.twists[l];
        (t.v + t.w.cross(p - self.about), t.w)
    }

    /// Lets two limbs hit one another, or not.
    pub fn set_hits(&mut self, a: usize, b: usize, hits: bool) {
        let n = self.limbs.len();
        self.hits[a * n + b] = hits;
        self.hits[b * n + a] = hits;
    }

    pub fn hits(&self, a: usize, b: usize) -> bool {
        self.hits[a * self.limbs.len() + b]
    }

    /// Whether one of two limbs hangs from the other.
    pub fn joined(&self, a: usize, b: usize) -> bool {
        self.limbs[a].parent == Some(b) || self.limbs[b].parent == Some(a)
    }

    /// Where the motors are to have the joints at the end of a frame of `dt`
    /// seconds, and where what the machine stands on is then.
    pub fn aim(&mut self, to: &[Stand], base: Frame, dt: f64) {
        for (l, want) in to.iter().enumerate().take(self.limbs.len()) {
            let aim = self.aims[l];
            let limb = &self.limbs[l];
            let held = |rate: f64, way: &Way| match way.speed {
                Some(most) if most > 0.0 => rate.clamp(-most, most),
                _ => rate,
            };
            let mut slides = [0.0; 3];
            for (k, (_, way)) in limb.slides.iter().enumerate().take(3) {
                slides[k] = held((want.slides[k] - aim.slides[k]) / dt, way);
            }
            let (mut angle, mut ball) = (0.0, DVec3::ZERO);
            match &limb.turn {
                Turn::No => {}
                Turn::About(way) => {
                    // The nearest way round: a wheel goes on turning.
                    let on = around(want.angle - aim.angle);
                    let within = |a: f64| {
                        way.lower.is_none_or(|lo| a >= lo - 1e-9)
                            && way.upper.is_none_or(|hi| a <= hi + 1e-9)
                    };
                    let tau = std::f64::consts::TAU;
                    let best = [on, on - tau, on + tau]
                        .into_iter()
                        .find(|by| within(aim.angle + by))
                        .unwrap_or(on);
                    angle = held(best / dt, way);
                }
                Turn::Every(way) => {
                    ball = shortest(aim.ball, want.ball) / dt;
                    if let Some(most) = way.speed.filter(|m| *m > 0.0) {
                        ball = ball.clamp_length_max(most);
                    }
                }
            }
            self.aim_rate[l] = (slides, angle, ball);
        }
        let w = shortest(self.base.rot, base.rot) / dt;
        self.base_moves = Twist {
            w,
            v: (base.pos - self.base.pos) / dt,
        };
        self.base_to = base;
    }

    /// At the end of a frame: the base where it was going, to the last bit.
    pub fn arrive(&mut self) {
        self.base = self.base_to;
        self.look();
    }

    /// The joints that follow others, where those have them.
    fn keep_in_step(&mut self) {
        for _ in 0..self.limbs.len() {
            let mut moved = false;
            for l in 0..self.limbs.len() {
                let Some(f) = self.limbs[l].follow else {
                    continue;
                };
                if f.limb >= self.limbs.len() || f.limb == l {
                    continue;
                }
                let first = |limb: &Limb, s: &Stand| match limb.turn {
                    Turn::About(_) => s.angle,
                    _ => s.slides[0],
                };
                let to = f.multiplier * first(&self.limbs[f.limb], &self.stands[f.limb]) + f.offset;
                let own = first(&self.limbs[l], &self.stands[l]);
                if (own - to).abs() > 1e-15 {
                    match self.limbs[l].turn {
                        Turn::About(_) => self.stands[l].angle = to,
                        _ => self.stands[l].slides[0] = to,
                    }
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
    }

    /// Works out where every limb is and how it moves, from its joints.
    fn look(&mut self) {
        self.about = self.base.pos;
        let mut slot = 0;
        for l in 0..self.limbs.len() {
            let limb = &self.limbs[l];
            let (under, mut twist) = match limb.parent {
                Some(p) => (self.places[p], self.twists[p]),
                None => (self.base, self.base_moves),
            };
            let rest = under.then(&limb.at);
            let stand = self.stands[l];
            let mut pos = rest.pos;
            for (k, (axis, _)) in limb.slides.iter().enumerate().take(3) {
                pos += rest.rot * (*axis * stand.slides[k]);
            }
            let (first, mut turn) = (slot, DQuat::IDENTITY);
            // The slides carry the turning: they are added to it first, though
            // the turn's own numbers come first.
            let turns = match limb.turn {
                Turn::No => 0,
                Turn::About(_) => 1,
                Turn::Every(_) => 3,
            };
            for (k, (axis, _)) in limb.slides.iter().enumerate().take(3) {
                let s = &mut self.slots[first + turns + k];
                s.moves = Twist {
                    w: DVec3::ZERO,
                    v: rest.rot * *axis,
                };
                let by = s.times * self.speeds[s.of];
                twist = twist.plus(s.moves.times(by));
            }
            let arm = pos - self.about;
            for k in 0..turns {
                let axis = match limb.turn {
                    Turn::Every(_) => rest.rot * [DVec3::X, DVec3::Y, DVec3::Z][k],
                    _ => rest.rot * DVec3::Z,
                };
                let s = &mut self.slots[first + k];
                s.moves = Twist {
                    w: axis,
                    v: arm.cross(axis),
                };
                let by = s.times * self.speeds[s.of];
                twist = twist.plus(s.moves.times(by));
            }
            match limb.turn {
                Turn::No => {}
                Turn::About(_) => turn = DQuat::from_rotation_z(stand.angle),
                Turn::Every(_) => turn = stand.ball,
            }
            slot += turns + limb.slides.len().min(3);
            self.places[l] = Frame {
                pos,
                rot: (rest.rot * turn).normalize(),
            };
            self.twists[l] = twist;
        }
    }

    /// Starts a step of `dt` seconds: the motors' aims moved on.
    pub(super) fn start(&mut self, dt: f64) {
        self.were.clone_from(&self.speeds);
        for (aim, rate) in self.aims.iter_mut().zip(&self.aim_rate) {
            for k in 0..3 {
                aim.slides[k] += rate.0[k] * dt;
            }
            aim.angle += rate.1 * dt;
            if rate.2 != DVec3::ZERO {
                aim.ball = turned(rate.2 * dt, aim.ball);
            }
        }
    }

    /// A step of `dt` seconds with nothing touched and nothing at its limit:
    /// the speeds as they would be, and how they answer to a push. Once more
    /// with [`Machine::overdone`]'s motors told apart, if there are any.
    pub(super) fn begin(&mut self, dt: f64, gravity: DVec3) {
        self.speeds.clone_from(&self.were);
        self.look();
        let count = self.limbs.len();
        // Outward: how each is already speeding up with no joint pushed, and
        // what it takes to have it so.
        let mut speeding = vec![Twist::default(); count];
        let mut weights = vec![Weight::NONE; count];
        let mut pushes = vec![Twist::default(); count];
        let jump = self.base_moves.plus(self.base_did.times(-1.0));
        let mut below = jump.times(1.0 / dt);
        below.v -= gravity;
        let mut slot = 0;
        for l in 0..count {
            let limb = &self.limbs[l];
            let (mut twist, mut a) = match limb.parent {
                Some(p) => (self.twists[p], speeding[p]),
                None => (self.base_moves, below),
            };
            let turns = match limb.turn {
                Turn::No => 0,
                Turn::About(_) => 1,
                Turn::Every(_) => 3,
            };
            let slides = limb.slides.len().min(3);
            for group in [slot + turns..slot + turns + slides, slot..slot + turns] {
                let mut on = twist;
                for s in &self.slots[group] {
                    let by = s.times * self.speeds[s.of];
                    a = a.plus(twist.carries(s.moves).times(by));
                    on = on.plus(s.moves.times(by));
                }
                twist = on;
            }
            slot += turns + slides;
            speeding[l] = a;
            let weight = self.weight(l, limb);
            weights[l] = weight;
            pushes[l] = weight
                .times(a)
                .plus(twist.carries_push(weight.times(twist)));
        }
        // Inward: what each joint carries.
        for l in (0..count).rev() {
            if let Some(p) = self.limbs[l].parent {
                pushes[p] = pushes[p].plus(pushes[l]);
                weights[p] = weights[p].plus(weights[l]);
            }
        }
        let n = self.n;
        let mut heavy = vec![0.0; n * n];
        let mut push = vec![0.0; n];
        // Where each limb's slots begin.
        let mut begins = Vec::with_capacity(count + 1);
        let mut at = 0;
        for l in 0..count {
            begins.push(at);
            while self.slots.get(at).is_some_and(|s| s.limb == l) {
                at += 1;
            }
        }
        begins.push(at);
        for i in 0..self.slots.len() {
            let (s, l) = (&self.slots[i], self.slots[i].limb);
            push[s.of] -= s.times * s.moves.dot(pushes[l]) * dt;
            let f = weights[l].times(s.moves);
            let mut up = Some(l);
            while let Some(u) = up {
                for (j, o) in self
                    .slots
                    .iter()
                    .enumerate()
                    .take(begins[u + 1])
                    .skip(begins[u])
                {
                    if u == l && j > i {
                        break;
                    }
                    let m = o.moves.dot(f) * s.times * o.times;
                    if i == j {
                        heavy[s.of * n + s.of] += m;
                    } else {
                        heavy[s.of * n + o.of] += m;
                        heavy[o.of * n + s.of] += m;
                    }
                }
                up = self.limbs[u].parent;
            }
        }
        // What it had, kept.
        for i in 0..n {
            for j in 0..n {
                push[i] += heavy[i * n + j] * self.speeds[j];
            }
        }
        // One that goes where it will has the momentum it had and what gravity
        // gave it, whatever its joints did meanwhile: to the last bit, or a
        // robot waving its arms in the air would drift.
        if let Some(had) = self.had {
            let whole = weights[0];
            let pull = Twist {
                w: DVec3::ZERO,
                v: gravity * dt,
            };
            let now = had.plus(whole.times(pull));
            for s in self.slots.iter().filter(|s| s.limb == 0) {
                push[s.of] = s.moves.dot(now);
            }
        }
        // The motors and the dampers, as they will be at the end of the step.
        let own: Vec<f64> = (0..n).map(|i| heavy[i * n + i]).collect();
        self.holds.clear();
        let mut motors = Vec::new();
        let free = self.is_free();
        let quick = self.motors.stiffness.max(0.0) * std::f64::consts::TAU;
        for i in 0..self.slots.len() {
            let s = &self.slots[i];
            let (stand, aim) = (&self.stands[s.limb], &self.aims[s.limb]);
            let rates = &self.aim_rate[s.limb];
            let (is, short, rate) = match s.part {
                Part::Slide(k) => (stand.slides[k], aim.slides[k] - stand.slides[k], rates.0[k]),
                Part::Angle => (stand.angle, aim.angle - stand.angle, rates.1),
                Part::Ball(k) => (0.0, shortest(stand.ball, aim.ball)[k], rates.2[k]),
            };
            let square = s.times * s.times;
            let mut hold = Hold {
                slot: i,
                lowest: f64::NEG_INFINITY,
                highest: f64::INFINITY,
                friction: s.way.friction.max(0.0) * dt,
                a: 0.0,
                b: 0.0,
                most: f64::INFINITY,
                held: s.held * dt,
            };
            heavy[s.of * n + s.of] += square * s.way.damping.max(0.0) * dt;
            if s.motor && quick > 0.0 {
                let of = own[s.of].max(self.least[i]);
                let (k, d) = (of * quick * quick, 2.0 * of * quick);
                // With what it takes to carry the machine's own weight and
                // swing, as an industrial arm's controller adds it: only what
                // it picks up pulls it off its mark. One that stands on its
                // own feet has nothing to reckon that from.
                let own = match free {
                    true => 0.0,
                    false => s.moves.dot(pushes[s.limb]),
                };
                let (a, b) = (dt * (k * short + d * rate + own), dt * d + dt * dt * k);
                let most = s.way.effort.filter(|e| *e > 0.0).map(|e| e * dt);
                if let (true, Some(most)) = (s.spent, most) {
                    (hold.a, hold.b, hold.most) = (a, b, most);
                } else {
                    heavy[s.of * n + s.of] += square * b;
                    push[s.of] += s.times * a;
                }
                motors.push((i, (a, b)));
            }
            // Up to the limit in this step and no further; back from beyond it
            // a fifth of the way.
            let to = |limit: f64, over: bool| (limit - is) / dt * if over { 0.2 } else { 1.0 };
            if let Some(lo) = s.way.lower {
                hold.lowest = to(lo, is < lo);
            }
            if let Some(hi) = s.way.upper {
                hold.highest = to(hi, is > hi);
            }
            let holds = hold.b > 0.0
                || hold.lowest.is_finite()
                || hold.highest.is_finite()
                || hold.friction > 0.0;
            if holds {
                self.holds.push(hold);
            }
        }
        for (i, push) in motors {
            self.slots[i].push = push;
        }
        self.answer = inverse(&heavy, n);
        for i in 0..n {
            self.speeds[i] = (0..n).map(|j| self.answer[i * n + j] * push[j]).sum();
        }
        // What held a joint a moment ago most likely still does.
        for h in 0..self.holds.len() {
            let hold = self.holds[h];
            if hold.held != 0.0 {
                self.push_slot(hold.slot, hold.held);
            }
        }
    }

    /// A push of one joint, and what every one's speed makes of it.
    fn push_slot(&mut self, slot: usize, by: f64) {
        let s = &self.slots[slot];
        let (of, by) = (s.of, by * s.times);
        for (i, speed) in self.speeds.iter_mut().enumerate() {
            *speed += self.answer[i * self.n + of] * by;
        }
    }

    /// One round of what holds the joints: limits, friction, and motors that
    /// can do no more.
    pub(super) fn hold(&mut self) {
        for h in 0..self.holds.len() {
            let hold = self.holds[h];
            let s = &self.slots[hold.slot];
            let k = s.times * s.times * self.answer[s.of * self.n + s.of];
            if k <= 0.0 {
                continue;
            }
            let speed = s.times * self.speeds[s.of];
            let to = hold.solve(speed - k * hold.held, k);
            if to != hold.held {
                self.holds[h].held = to;
                self.push_slot(hold.slot, to - hold.held);
            }
        }
    }

    /// Whether a motor reckoned strong enough turns out to push more than it
    /// can: the step is to be worked out again, with it told.
    pub(super) fn overdone(&mut self, dt: f64) -> bool {
        let mut any = false;
        for i in 0..self.slots.len() {
            let s = &self.slots[i];
            let Some(most) = s.way.effort.filter(|e| s.motor && *e > 0.0) else {
                continue;
            };
            let push = s.push.0 - s.push.1 * s.times * self.speeds[s.of];
            if !s.spent && push.abs() > most * dt * 1.001 {
                self.slots[i].spent = true;
                self.slots[i].held = most.copysign(push);
                any = true;
            }
        }
        any
    }

    /// Moves everything on by a step at the speeds there now are.
    pub(super) fn finish(&mut self, dt: f64) {
        for s in &mut self.slots {
            s.held = 0.0;
        }
        for h in &self.holds {
            let s = &mut self.slots[h.slot];
            s.held = h.held / dt;
            if s.spent {
                let push = h.a - h.b * s.times * self.speeds[s.of];
                s.spent = push.abs() > h.most * 0.7;
                if !s.spent {
                    s.held = 0.0;
                }
            }
        }
        // As it goes now, where it still is.
        if self.is_free() {
            self.look();
            self.had = Some(self.momentum());
        }
        let mut balls = vec![DVec3::ZERO; self.limbs.len()];
        for s in &self.slots {
            let by = s.times * self.speeds[s.of] * dt;
            let stand = &mut self.stands[s.limb];
            match s.part {
                Part::Slide(k) => stand.slides[k] += by,
                Part::Angle => stand.angle += by,
                Part::Ball(k) => balls[s.limb][k] = by,
            }
        }
        for (stand, by) in self.stands.iter_mut().zip(balls) {
            if by != DVec3::ZERO {
                stand.ball = turned(by, stand.ball);
            }
        }
        self.keep_in_step();
        self.base.pos += self.base_moves.v * dt;
        if self.base_moves.w != DVec3::ZERO {
            self.base.rot = turned(self.base_moves.w * dt, self.base.rot);
        }
        self.base_did = self.base_moves;
        self.look();
    }

    /// Whether its first limb goes where it will.
    fn is_free(&self) -> bool {
        let first = self.limbs.first();
        first.is_some_and(|l| l.slides.len() == 3 && matches!(l.turn, Turn::Every(_)) && !l.motor)
    }

    /// All its momentum, about where everything is taken about.
    fn momentum(&self) -> Twist {
        let each = self.limbs.iter().enumerate().zip(&self.twists);
        each.map(|((l, limb), t)| self.weight(l, limb).times(*t))
            .fold(Twist::default(), Twist::plus)
    }

    fn weight(&self, l: usize, limb: &Limb) -> Weight {
        let place = self.places[l];
        let centre = place.point(limb.centre) - self.about;
        let turn = DMat3::from_quat(place.rot);
        Weight {
            mass: limb.mass,
            first: centre * limb.mass,
            second: turn * limb.inertia * turn.transpose() + point_inertia(limb.mass, centre),
        }
    }

    /// How a point of a limb moves with each number solved for, and how it
    /// moves with none of them.
    pub(super) fn point_moves(&self, l: usize, p: DVec3) -> (Vec<DVec3>, DVec3) {
        let arm = p - self.about;
        let mut out = vec![DVec3::ZERO; self.n];
        let mut at = Some(l);
        while let Some(a) = at {
            for s in self.slots.iter().filter(|s| s.limb == a) {
                out[s.of] += (s.moves.v + s.moves.w.cross(arm)) * s.times;
            }
            at = self.limbs[a].parent;
        }
        let base = self.base_moves;
        (out, base.v + base.w.cross(arm))
    }

    /// What a push along each axis, where `moves` says, does to every number's
    /// speed.
    pub(super) fn answers(&self, moves: &[DVec3]) -> Vec<DVec3> {
        let n = self.n;
        (0..n)
            .map(|i| {
                moves
                    .iter()
                    .enumerate()
                    .map(|(j, m)| *m * self.answer[i * n + j])
                    .sum()
            })
            .collect()
    }

    pub(super) fn speed_of(&self, moves: &[DVec3]) -> DVec3 {
        moves.iter().zip(&self.speeds).map(|(m, s)| *m * *s).sum()
    }

    pub(super) fn push(&mut self, answers: &[DVec3], by: DVec3) {
        for (speed, a) in self.speeds.iter_mut().zip(answers) {
            *speed += a.dot(by);
        }
    }

    /// The push of a joint's motor over the last step, N·m or N, its first way
    /// of moving: for a test to see that it is no more than it can.
    #[cfg(test)]
    pub(super) fn motor_push(&self, l: usize, dt: f64) -> f64 {
        let Some(s) = self.slots.iter().find(|s| s.limb == l) else {
            return 0.0;
        };
        let push = (s.push.0 - s.push.1 * s.times * self.speeds[s.of]) / dt;
        match s.way.effort.filter(|_| s.spent) {
            Some(most) => push.clamp(-most, most),
            None => push,
        }
    }

    /// The energy it has, moving and by its height.
    #[cfg(test)]
    pub(super) fn energy(&self, gravity: DVec3) -> f64 {
        (0..self.limbs.len())
            .map(|l| {
                let limb = &self.limbs[l];
                let centre = self.places[l].point(limb.centre);
                let (v, w) = self.speed_at(l, centre);
                let turn = DMat3::from_quat(self.places[l].rot);
                let inertia = turn * limb.inertia * turn.transpose();
                limb.mass * (0.5 * v.length_squared() - gravity.dot(centre))
                    + 0.5 * w.dot(inertia * w)
            })
            .sum()
    }
}

/// The inverse of a symmetric matrix that weighs something every way, by its
/// Cholesky factor.
fn inverse(m: &[f64], n: usize) -> Vec<f64> {
    let mut l = m.to_vec();
    for j in 0..n {
        let mut d = l[j * n + j];
        for k in 0..j {
            d -= l[j * n + k] * l[j * n + k];
        }
        // Two joints that do the same thing weigh nothing apart.
        let d = d.max(m[j * n + j].abs() * 1e-10).max(1e-15).sqrt();
        l[j * n + j] = d;
        for i in j + 1..n {
            let mut v = l[i * n + j];
            for k in 0..j {
                v -= l[i * n + k] * l[j * n + k];
            }
            l[i * n + j] = v / d;
        }
    }
    let mut out = vec![0.0; n * n];
    let mut x = vec![0.0; n];
    for c in 0..n {
        x.fill(0.0);
        x[c] = 1.0;
        for i in c..n {
            let mut v = x[i];
            for k in c..i {
                v -= l[i * n + k] * x[k];
            }
            x[i] = v / l[i * n + i];
        }
        for i in (0..n).rev() {
            let mut v = x[i];
            for k in i + 1..n {
                v -= l[k * n + i] * x[k];
            }
            x[i] = v / l[i * n + i];
        }
        for i in 0..n {
            out[i * n + c] = x[i];
        }
    }
    out
}

#[cfg(test)]
mod tests;
