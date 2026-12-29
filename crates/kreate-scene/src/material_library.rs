//! Physical materials: what a part is made of, as Fusion's library has them.
//!
//! Each is a look and a density together — oak is brown, fairly rough and
//! 750 kg/m³ — so choosing one paints a part and weighs it in one step. The
//! densities are typical handbook values, good for a mass estimate and not
//! for a certificate.
//!
//! The look is the standard surface's numbers and, over them, a [`Finish`]:
//! what makes the stuff read as itself — oak's growth rings, marble's veins,
//! the hairlines of brushed steel, the pits of a casting. Each is a shading
//! graph of procedural textures read at the point's place in its object, in
//! metres: no images and no UVs, so any shape takes it without a seam, the
//! same in the viewport and the render, and a ring is millimetres apart on a
//! cup and on a table alike. What is built of parts that lie each its own way
//! — a door's stiles and rails — has UVs that follow them, in metres, and
//! takes [`PhysicalMaterial::along_uv`], which reads the same finish there.
//!
//! Ids are stable — they are what a material remembers it came from, and what
//! a script names — and only ever appended. Names are the catalogue's, as
//! `physical-<id>`, so the list reads in the user's language.

use kreate_math::{SceneRgb, Srgb};

use crate::document::{Material, MaterialMap};
use crate::shader::{Link, MathOp, Node, NodeKind, RampMode, ShaderGraph, WaveKind, RAMP_STOPS};

/// Which shelf of the library a material is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Metal,
    Plastic,
    Wood,
    Glass,
    Stone,
    Rubber,
    /// Paint over metal: a car's, under its clear coat; a powder coat.
    Paint,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Metal,
        Category::Plastic,
        Category::Paint,
        Category::Wood,
        Category::Glass,
        Category::Stone,
        Category::Rubber,
    ];

    /// The catalogue key of its name.
    pub fn name_key(self) -> &'static str {
        match self {
            Category::Metal => "physical-category-metal",
            Category::Plastic => "physical-category-plastic",
            Category::Wood => "physical-category-wood",
            Category::Glass => "physical-category-glass",
            Category::Stone => "physical-category-stone",
            Category::Rubber => "physical-category-rubber",
            Category::Paint => "physical-category-paint",
        }
    }
}

/// What the surface of a material looks like close to: the pattern laid
/// over its colour, roughness and normal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    /// Nothing over the numbers: a mirror, clear glass, a glaze.
    Plain,
    /// The roughness wandering a little across the surface, as no real
    /// polish is even: what keeps a machined metal or a gloss from looking
    /// like a render.
    Satin,
    /// Hairlines along the object's X: brushed or ground metal.
    Brushed,
    /// Fine pits and a blotchy colour: a casting, a fibre board.
    Cast,
    /// A fine texture moulded in: most plastic parts, rubber.
    Molded,
    /// Growth rings round a line along X, bent and figured: timber.
    Wood,
    /// Boards of it laid along X, each cut from somewhere else: a floor.
    Boards,
    /// Courses of bricks in mortar, breaking joint, up Z.
    Bricks,
    /// Thin dark veins wandering through it.
    Marble,
    /// Speckled grains of three tones.
    Granite,
    /// Blotched, with pits and aggregate.
    Concrete,
    /// A pebbled grain.
    Leather,
    /// Fine bumps that scatter what is seen through: frosted glass.
    Frosted,
}

/// One entry in the library.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicalMaterial {
    pub id: &'static str,
    pub category: Category,
    /// The base colour as authored, `0xRRGGBB` in sRGB.
    pub color: u32,
    pub metallic: f32,
    pub roughness: f32,
    /// Zero for an opaque solid; near one for clear glass and plastics.
    pub transmission: f32,
    pub ior: f32,
    /// Kilograms per cubic metre.
    pub density: f64,
    pub finish: Finish,
    /// A clear coat over it, nought to one: a car's lacquer, a varnish.
    /// What gives paint its second, sharper highlight over the colour's
    /// own soft one.
    pub coat: f32,
}

impl PhysicalMaterial {
    /// The catalogue key of its name.
    pub fn name_key(&self) -> String {
        format!("physical-{}", self.id.replace('_', "-"))
    }

    /// The material this makes, called `name`: the numbers, and its finish
    /// as the material's graph. Turning the graph off (Use Nodes) leaves the
    /// plain numbers, which are the same stuff without the close-up.
    pub fn material(&self, name: &str) -> Material {
        self.read_at(name, Read::Object)
    }

    /// The same, its finish read at the UVs, U along the grain and a metre to
    /// the unit: for what is built of parts lying each its own way.
    pub fn along_uv(&self, name: &str) -> Material {
        self.read_at(name, Read::Uv)
    }

    fn read_at(&self, name: &str, read: Read) -> Material {
        let mut material = Material {
            name: name.to_string(),
            base_color: Srgb::from_hex(self.color).as_reflectance(),
            metallic: self.metallic,
            roughness: self.roughness,
            transmission: self.transmission,
            ior: self.ior,
            density: Some(self.density),
            physical: Some(self.id.to_string()),
            ..Material::default()
        };
        if self.coat > 0.0 {
            material.layers.coat = self.coat;
            material.layers.coat_roughness = 0.03;
        }
        material.graph = finish_graph(&material, self.finish, read);
        material
    }

    const fn with(mut self, finish: Finish) -> Self {
        self.finish = finish;
        self
    }

    /// Under a clear coat.
    const fn coated(mut self) -> Self {
        self.coat = 1.0;
        self
    }
}

/// Where a finish reads the point it is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    /// Its place in its object.
    Object,
    /// Its UV.
    Uv,
}

/// A graph being built: nodes added and wired, each by what this file
/// knows of their sockets — so a failure is a mistake here, not the caller's.
struct Builder {
    graph: ShaderGraph,
    /// The node and the socket every texture reads its point from; the
    /// point's place in its object, which needs no node, while there is none.
    point: Option<(usize, usize)>,
}

/// What a surface laid in courses is made of, as nodes with their number out
/// of socket 0.
struct Courses {
    /// None in a joint, one on the face of a piece.
    face: usize,
    /// A number each piece has its own of, about a half.
    piece: usize,
    /// How far across its course a point is, in metres.
    across: usize,
    /// How far along, in metres, over all the pieces.
    along: usize,
}

/// The surface's inputs, by number.
const BASE: usize = 0;
const ROUGHNESS: usize = 2;
const NORMAL: usize = 3;

impl Builder {
    fn add(&mut self, name: &str, kind: NodeKind) -> usize {
        self.graph
            .add_node(Node::new(name, kind))
            .expect("only a surface is refused")
    }

    /// An input of the surface that a picture of the material feeds already
    /// is the picture's: what is chosen for one part is more than the pattern.
    fn wire(&mut self, from: usize, from_socket: usize, to: usize, to_socket: usize) {
        if to == 0 && self.graph.incoming(0, to_socket).is_some() {
            return;
        }
        self.graph
            .link(Link {
                from_node: from,
                from_socket,
                to_node: to,
                to_socket,
            })
            .expect("the sockets agree");
    }

    /// Fractal noise read at the point (or at `at`, a coordinate), its
    /// number out of socket 0.
    fn noise(&mut self, name: &str, scale: f32, detail: f32, at: Option<usize>) -> usize {
        let n = self.add(
            name,
            NodeKind::Noise {
                scale,
                detail,
                roughness: 0.55,
                distortion: 0.0,
            },
        );
        self.read(n, 4, at);
        n
    }

    /// Has a texture read `at`, or else the point.
    fn read(&mut self, texture: usize, socket: usize, at: Option<usize>) {
        if let Some((node, out)) = at.map(|at| (at, 0)).or(self.point) {
            self.wire(node, out, texture, socket);
        }
    }

    /// One number of two, or of one and `b`.
    fn math(&mut self, name: &str, op: MathOp, a: usize, b: Result<usize, f32>) -> usize {
        let n = self.add(
            name,
            NodeKind::Math {
                op,
                a: 0.0,
                b: b.err().unwrap_or(0.0),
            },
        );
        self.wire(a, 0, n, 0);
        if let Ok(b) = b {
            self.wire(b, 0, n, 1);
        }
        n
    }

    /// `value` from `from` taken to `to`, and no further.
    fn range(&mut self, name: &str, value: usize, from: (f32, f32), to: (f32, f32)) -> usize {
        let n = self.add(
            name,
            NodeKind::MapRange {
                value: 0.5,
                from_min: from.0,
                from_max: from.1,
                to_min: to.0,
                to_max: to.1,
            },
        );
        self.wire(value, 0, n, 0);
        n
    }

    /// Pieces `long` × `course` metres, each course shifted by `bond` of a
    /// piece from the last, `joint` metres between them. `up` has the courses
    /// go up Z, along whichever way a wall runs; else they lie in XY.
    fn courses(&mut self, long: f32, course: f32, bond: f32, joint: f32, up: bool) -> Courses {
        let (point, out) = self.point.unwrap_or_else(|| {
            let n = self.add("Point", NodeKind::TexCoord);
            (n, 0)
        });
        let up = up && self.point.is_none();
        let xyz = self.add("Along and across", NodeKind::SeparateXyz);
        self.wire(point, out, xyz, 0);
        let axis = |g: &mut Self, name: &str, socket: usize| {
            let n = g.add(
                name,
                NodeKind::Math {
                    op: MathOp::Add,
                    a: 0.0,
                    b: 0.0,
                },
            );
            g.wire(xyz, socket, n, 0);
            n
        };
        let along = axis(self, "Along", 0);
        if up {
            self.wire(xyz, 1, along, 1);
        }
        let across = axis(self, "Across", if up { 2 } else { 1 });
        let rows = self.math("Courses", MathOp::Divide, across, Err(course));
        let row = self.math("Course", MathOp::Floor, rows, Err(0.0));
        let step = self.math("Bond", MathOp::Multiply, row, Err(bond));
        let step = self.math("Shift", MathOp::Fraction, step, Err(0.0));
        let pieces = self.math("Pieces", MathOp::Divide, along, Err(long));
        let pieces = self.math("Laid", MathOp::Add, pieces, Ok(step));
        let one = self.math("Piece", MathOp::Floor, pieces, Err(0.0));
        // How near a piece's edges: from its middle, as a part of its size.
        let inside = |g: &mut Self, name: &str, at: usize, size: f32| {
            let part = g.math(name, MathOp::Fraction, at, Err(0.0));
            let off = g.math("From the middle", MathOp::Subtract, part, Err(0.5));
            let off = g.math("Off", MathOp::Absolute, off, Err(0.0));
            let edge = 0.5 - 0.5 * joint / size;
            let soft = (0.35 * joint / size).min(edge);
            (part, g.range("Edge", off, (edge - soft, edge), (1.0, 0.0)))
        };
        let (_, ends) = inside(self, "Along a piece", pieces, long);
        let (part, sides) = inside(self, "Across a piece", rows, course);
        let face = self.math("Face", MathOp::Minimum, ends, Ok(sides));
        let id = self.add("Which", NodeKind::CombineXyz([0.0, 0.0, 0.37]));
        self.wire(one, 0, id, 0);
        self.wire(row, 0, id, 1);
        // Read between the points where such noise is always a half.
        let piece = self.noise("Its own", 3.77, 1.0, Some(id));
        let across = self.math("Across it", MathOp::Multiply, part, Err(course));
        Courses {
            face,
            piece,
            across,
            along,
        }
    }

    /// Timber's colour and its rings, `c` being its middle tone, with its open
    /// pores as a bump: rings round a line along X, a little way off the part
    /// — as a board is sawn from beside a trunk's heart — a few mm apart, bent
    /// by slow noise so no two are alike.
    fn timber(&mut self, c: SceneRgb) -> (usize, usize) {
        let at = self.stretched("Trunk", [0.08, 1.0, 1.0], [0.0, 0.07, 0.045]);
        let rings = self.add(
            "Rings",
            NodeKind::Wave {
                kind: WaveKind::Rings,
                scale: 55.0,
                distortion: 7.0,
                detail: 3.0,
                detail_scale: 0.5,
            },
        );
        self.wire(at, 0, rings, 4);
        let wood = self.ramp(
            "Early and late wood",
            rings,
            1,
            RampMode::Ease,
            &[
                (0.0, shade(c, 1.08)),
                (0.6, c),
                (0.88, shade(c, 0.74)),
                (1.0, shade(c, 0.68)),
            ],
        );
        (self.figured(wood), rings)
    }

    /// The same for a board or a veneer: sawn past the rings, not across them,
    /// so they show as long flames and loops, wide in one place and close in
    /// another. Read at `board`'s point where it has one of its own; the fine
    /// streaks are read at the surface's, which fades them with distance.
    fn sawn(&mut self, c: SceneRgb, board: Option<usize>) -> (usize, usize) {
        let at = self.add(
            "Sawn",
            NodeKind::Mapping {
                location: [0.0; 3],
                rotation: [0.0; 3],
                scale: [0.35, 4.5, 4.5],
            },
        );
        self.read(at, 0, board);
        let rings = self.add(
            "Rings",
            NodeKind::Wave {
                kind: WaveKind::Bands,
                scale: 1.0,
                distortion: 32.0,
                detail: 2.0,
                detail_scale: 1.0,
            },
        );
        self.wire(at, 0, rings, 4);
        let wood = self.ramp(
            "Early and late wood",
            rings,
            1,
            RampMode::Ease,
            &[
                (0.0, shade(c, 1.06)),
                (0.55, c),
                (0.86, shade(c, 0.9)),
                (1.0, shade(c, 0.83)),
            ],
        );
        (self.figured(wood), rings)
    }

    /// Streaks long in X, over a wood's colour.
    fn figured(&mut self, wood: usize) -> usize {
        let streak_at = self.stretched("Along the grain", [6.0, 260.0, 260.0], [0.0; 3]);
        let streaks = self.noise("Figure", 1.0, 3.0, Some(streak_at));
        let lift = self.range("Figure strength", streaks, (0.25, 0.75), (0.82, 1.06));
        self.tinted("Wood", wood, lift)
    }

    /// A colour times a number.
    fn tinted(&mut self, name: &str, colour: usize, by: usize) -> usize {
        let grey = self.add("Figure tint", NodeKind::CombineRgb([1.0; 3]));
        for channel in 0..3 {
            self.wire(by, 0, grey, channel);
        }
        let n = self.add(name, NodeKind::Multiply);
        self.wire(colour, 0, n, 0);
        self.wire(grey, 0, n, 1);
        n
    }

    /// `dark` in the joints, `colour` on the pieces.
    fn jointed(&mut self, face: usize, dark: SceneRgb, colour: usize) -> usize {
        let mix = self.add("Colour", NodeKind::MixColor { factor: 1.0 });
        let joint = self.add("Joints", NodeKind::Color(dark));
        self.wire(face, 0, mix, 0);
        self.wire(joint, 0, mix, 1);
        self.wire(colour, 0, mix, 2);
        mix
    }

    /// The point stretched: `scale` per axis, so a texture read at it runs
    /// long along the axis scaled least.
    fn stretched(&mut self, name: &str, scale: [f32; 3], location: [f32; 3]) -> usize {
        let n = self.add(
            name,
            NodeKind::Mapping {
                location,
                rotation: [0.0; 3],
                scale,
            },
        );
        self.read(n, 0, None);
        n
    }

    /// The roughness, from `lo` to `hi` as `value`'s socket 0 goes from
    /// `from.0` to `from.1`.
    fn roughness_by(&mut self, value: usize, socket: usize, from: (f32, f32), lo: f32, hi: f32) {
        let r = self.add(
            "Roughness",
            NodeKind::MapRange {
                value: 0.5,
                from_min: from.0,
                from_max: from.1,
                to_min: lo.clamp(0.0, 1.0),
                to_max: hi.clamp(0.0, 1.0),
            },
        );
        self.wire(value, socket, r, 0);
        self.wire(r, 0, 0, ROUGHNESS);
    }

    /// The surface bumped by `height`'s number: `depth` metres from its
    /// lowest to its highest.
    fn bump(&mut self, height: usize, socket: usize, strength: f32, depth: f32) {
        let b = self.add(
            "Bump",
            NodeKind::Bump {
                strength,
                distance: depth,
            },
        );
        self.wire(height, socket, b, 2);
        self.wire(b, 0, 0, NORMAL);
    }

    /// A colour ramp of up to eight stops, from `value`'s number.
    fn ramp(
        &mut self,
        name: &str,
        value: usize,
        socket: usize,
        mode: RampMode,
        stops: &[(f32, SceneRgb)],
    ) -> usize {
        let mut all = [(1.0, SceneRgb::new(0.0, 0.0, 0.0)); RAMP_STOPS];
        for (slot, stop) in all.iter_mut().zip(stops) {
            *slot = *stop;
        }
        let r = self.add(
            name,
            NodeKind::ColorRamp {
                interpolation: mode,
                count: stops.len().min(RAMP_STOPS) as u8,
                stops: all,
            },
        );
        self.wire(value, socket, r, 0);
        r
    }

    /// The base colour blotched: `low` to `high` by slow noise.
    fn blotched(&mut self, scale: f32, low: SceneRgb, high: SceneRgb) -> usize {
        let n = self.noise("Blotches", scale, 3.0, None);
        let mix = self.add("Colour", NodeKind::MixColor { factor: 0.5 });
        let (a, b) = (
            self.add("Dark", NodeKind::Color(low)),
            self.add("Light", NodeKind::Color(high)),
        );
        self.wire(n, 0, mix, 0);
        self.wire(a, 0, mix, 1);
        self.wire(b, 0, mix, 2);
        mix
    }
}

/// `c` times `k`, held below one: a shade of a colour.
fn shade(c: SceneRgb, k: f32) -> SceneRgb {
    SceneRgb::new(
        (c.r * k).min(0.95),
        (c.g * k).min(0.95),
        (c.b * k).min(0.95),
    )
}

/// The graph that gives `material` its finish; `None` for a plain one.
///
/// Scales are in metres, as the textures read the point in its object:
/// a noise of scale 1000 has its bumps a millimetre apart. Depths are kept
/// to fractions of a millimetre — a finish is felt more than seen.
fn finish_graph(material: &Material, finish: Finish, read: Read) -> Option<ShaderGraph> {
    if finish == Finish::Plain {
        return None;
    }
    let c = material.base_color;
    let r = material.roughness;
    let mut g = Builder {
        graph: ShaderGraph::for_material(material),
        point: None,
    };
    if read == Read::Uv {
        g.point = Some((g.add("UV", NodeKind::TexCoord), 1));
    }
    match finish {
        Finish::Plain => {}
        Finish::Satin => {
            let n = g.noise("Polish", 70.0, 3.0, None);
            g.roughness_by(n, 0, (0.3, 0.7), r * 0.85, r * 1.15);
        }
        Finish::Brushed => {
            // Long along X, under a millimetre across: finer, and a screen
            // shows it as sand rather than lines.
            let at = g.stretched("Along X", [6.0, 1200.0, 1200.0], [0.0; 3]);
            let n = g.noise("Hairlines", 1.0, 2.0, Some(at));
            g.bump(n, 0, 0.3, 0.00003);
            g.roughness_by(n, 0, (0.2, 0.8), r * 0.7, r * 1.3);
        }
        Finish::Cast => {
            let colour = g.blotched(12.0, shade(c, 0.82), shade(c, 1.1));
            g.wire(colour, 0, 0, BASE);
            let pits = g.noise("Pits", 900.0, 3.0, None);
            g.bump(pits, 0, 0.5, 0.00015);
            let wander = g.noise("Wear", 25.0, 2.0, None);
            g.roughness_by(wander, 0, (0.3, 0.7), r * 0.85, r * 1.1);
        }
        Finish::Molded => {
            let grain = g.noise("Texture", 1800.0, 2.0, None);
            g.bump(grain, 0, 0.25, 0.00004);
            let wander = g.noise("Sheen", 30.0, 2.0, None);
            g.roughness_by(wander, 0, (0.3, 0.7), r * 0.9, r * 1.1);
        }
        Finish::Wood => {
            let (wood, rings) = match read {
                Read::Object => g.timber(c),
                Read::Uv => g.sawn(c, None),
            };
            g.wire(wood, 0, 0, BASE);
            // Open pores along the grain, and the late wood a little glossier.
            let pore_at = g.stretched("Pores", [40.0, 3000.0, 3000.0], [0.0; 3]);
            let pores = g.noise("Pores", 1.0, 2.0, Some(pore_at));
            g.bump(pores, 0, 0.3, 0.00005);
            g.roughness_by(rings, 1, (0.0, 1.0), r * 1.1, r * 0.8);
        }
        Finish::Boards => {
            let laid = g.courses(1.8, 0.14, 0.381_97, 0.002, false);
            // Each board from another part of another trunk.
            let from = g.math("From where", MathOp::Multiply, laid.piece, Err(31.0));
            let from = g.math("Along it", MathOp::Add, laid.along, Ok(from));
            let deep = g.math("How deep", MathOp::Multiply, laid.piece, Err(0.17));
            let at = g.add("Board", NodeKind::CombineXyz([0.0; 3]));
            g.wire(from, 0, at, 0);
            g.wire(laid.across, 0, at, 1);
            g.wire(deep, 0, at, 2);
            let (wood, rings) = g.sawn(c, Some(at));
            let tone = g.range("Its tone", laid.piece, (0.25, 0.75), (0.8, 1.16));
            let wood = g.tinted("Boards", wood, tone);
            let floor = g.jointed(laid.face, shade(c, 0.16), wood);
            g.wire(floor, 0, 0, BASE);
            g.bump(laid.face, 0, 0.6, 0.0006);
            g.roughness_by(rings, 1, (0.0, 1.0), r * 1.1, r * 0.8);
        }
        Finish::Bricks => {
            let laid = g.courses(0.225, 0.075, 0.5, 0.01, true);
            let tones = g.ramp(
                "Bricks",
                laid.piece,
                0,
                RampMode::Linear,
                &[
                    (0.25, shade(c, 0.62)),
                    (0.42, shade(c, 0.92)),
                    (0.6, shade(c, 1.08)),
                    (0.75, shade(c, 1.35)),
                ],
            );
            let grain = g.noise("Fired", 160.0, 3.0, None);
            let lift = g.range("Fired tone", grain, (0.25, 0.75), (0.8, 1.15));
            let brick = g.tinted("Brick", tones, lift);
            let mortar = SceneRgb::new(0.45, 0.43, 0.4);
            let wall = g.jointed(laid.face, mortar, brick);
            g.wire(wall, 0, 0, BASE);
            let rough = g.math("Grit", MathOp::Multiply, grain, Err(0.35));
            let height = g.math("Height", MathOp::Add, laid.face, Ok(rough));
            g.bump(height, 0, 0.8, 0.004);
        }
        Finish::Marble => {
            let veins = g.add(
                "Veins",
                NodeKind::Wave {
                    kind: WaveKind::Bands,
                    scale: 7.0,
                    distortion: 16.0,
                    detail: 5.0,
                    detail_scale: 1.5,
                },
            );
            g.read(veins, 4, None);
            let stone = g.ramp(
                "Marble",
                veins,
                1,
                RampMode::Linear,
                &[
                    (0.0, shade(c, 0.42)),
                    (0.05, shade(c, 0.78)),
                    (0.18, shade(c, 0.97)),
                    (1.0, c),
                ],
            );
            g.wire(stone, 0, 0, BASE);
            let wander = g.noise("Polish", 20.0, 2.0, None);
            g.roughness_by(wander, 0, (0.3, 0.7), r * 0.8, r * 1.3);
        }
        Finish::Granite => {
            let grains = g.noise("Grains", 450.0, 2.0, None);
            let stone = g.ramp(
                "Granite",
                grains,
                0,
                RampMode::Constant,
                &[
                    (0.0, shade(c, 0.35)),
                    (0.4, c),
                    (0.58, shade(c, 1.7)),
                    (0.66, shade(c, 0.55)),
                ],
            );
            g.wire(stone, 0, 0, BASE);
            g.roughness_by(grains, 0, (0.3, 0.7), r * 0.7, r * 1.3);
        }
        Finish::Concrete => {
            let colour = g.blotched(30.0, shade(c, 0.72), shade(c, 1.15));
            g.wire(colour, 0, 0, BASE);
            let pits = g.add(
                "Pores",
                NodeKind::Voronoi {
                    scale: 600.0,
                    randomness: 1.0,
                },
            );
            g.read(pits, 2, None);
            g.bump(pits, 0, 0.6, 0.0003);
            let wander = g.noise("Trowel", 8.0, 3.0, None);
            g.roughness_by(wander, 0, (0.3, 0.7), r * 0.85, (r * 1.1).min(1.0));
        }
        Finish::Leather => {
            let pebbles = g.add(
                "Grain",
                NodeKind::Voronoi {
                    scale: 900.0,
                    randomness: 1.0,
                },
            );
            g.read(pebbles, 2, None);
            g.bump(pebbles, 0, 0.6, 0.0001);
            let colour = g.blotched(30.0, shade(c, 0.85), shade(c, 1.12));
            g.wire(colour, 0, 0, BASE);
            g.roughness_by(pebbles, 0, (0.0, 0.6), r * 0.8, r * 1.15);
        }
        Finish::Frosted => {
            let frost = g.noise("Frost", 1500.0, 2.0, None);
            g.bump(frost, 0, 0.8, 0.00005);
        }
    }
    g.graph.drop_idle();
    g.graph.arrange();
    Some(g.graph)
}

/// The finish of a material that is as the library makes it, and where it is
/// read: its nodes are the pattern this stuff has in the material's own
/// colour, roughness and pictures, and nobody has changed them. `None` for any
/// other.
fn own_finish(material: &Material) -> Option<(Finish, Read)> {
    let finish = find(material.physical.as_deref()?)?.finish;
    let graph = material.graph.as_ref()?;
    [Read::Object, Read::Uv]
        .into_iter()
        .find(|read| finish_graph(material, finish, *read).is_some_and(|g| graph.draws_as(&g)))
        .map(|read| (finish, read))
}

/// Whether its nodes are the library's, and go with its numbers.
pub fn has_own_finish(material: &Material) -> bool {
    own_finish(material).is_some()
}

/// Whether a material still is what the library makes: this stuff, as nobody
/// has changed it.
pub fn is_as_made(material: &Material) -> bool {
    let Some(entry) = material.physical.as_deref().and_then(find) else {
        return false;
    };
    let made = match own_finish(material) {
        Some((_, read)) => entry.read_at(&material.name, read),
        None => entry.material(&material.name),
    };
    let told = |m: &Material| {
        (
            (m.base_color, m.metallic, m.roughness, m.alpha),
            (m.transmission, m.ior, m.thin, m.alpha_clip),
            (m.emission_strength, m.layers, m.density),
            MaterialMap::ALL.map(|map| m.map(map)),
        )
    };
    let drawn = match (&material.graph, &made.graph) {
        (Some(nodes), Some(made)) => nodes.draws_as(made),
        (nodes, made) => nodes.is_none() && made.is_none(),
    };
    drawn && told(material) == told(&made)
}

/// The colour, the metal and the roughness a material has where nobody chose
/// them: those of the stuff it was made as, or what a new one starts with.
pub fn own_numbers(material: &Material) -> (kreate_math::SceneRgb, f32, f32) {
    match material.physical.as_deref().and_then(find) {
        Some(entry) => (
            Srgb::from_hex(entry.color).as_reflectance(),
            entry.metallic,
            entry.roughness,
        ),
        None => {
            let new = Material::default();
            (new.base_color, new.metallic, new.roughness)
        }
    }
}

/// Changes a material's numbers and pictures. One that is as the library makes
/// it has its pattern made again of them: oak in a darker colour is still oak,
/// and its grain darker with it.
pub fn change(material: &mut Material, by: impl FnOnce(&mut Material)) {
    let finish = own_finish(material);
    by(material);
    if let Some((finish, read)) = finish {
        material.graph = finish_graph(material, finish, read);
    }
}

const fn solid(
    id: &'static str,
    category: Category,
    color: u32,
    metallic: f32,
    roughness: f32,
    density: f64,
) -> PhysicalMaterial {
    PhysicalMaterial {
        id,
        category,
        color,
        metallic,
        roughness,
        transmission: 0.0,
        ior: 1.5,
        density,
        finish: Finish::Satin,
        coat: 0.0,
    }
}

const fn clear(
    id: &'static str,
    category: Category,
    color: u32,
    roughness: f32,
    transmission: f32,
    ior: f32,
    density: f64,
) -> PhysicalMaterial {
    PhysicalMaterial {
        id,
        category,
        color,
        metallic: 0.0,
        roughness,
        transmission,
        ior,
        density,
        finish: Finish::Plain,
        coat: 0.0,
    }
}

use Category::*;

/// The library, shelf by shelf.
pub const LIBRARY: &[PhysicalMaterial] = &[
    // Metals: the colour is the reflection's, as a metal has no other.
    solid("steel", Metal, 0x9A9DA1, 1.0, 0.35, 7850.0),
    solid("stainless_steel", Metal, 0xC4C6C8, 1.0, 0.22, 8000.0),
    solid("brushed_steel", Metal, 0xAEB1B4, 1.0, 0.45, 7850.0).with(Finish::Brushed),
    solid("aluminum", Metal, 0xD6D8DA, 1.0, 0.3, 2700.0),
    solid("anodized_aluminum_black", Metal, 0x2A2B2E, 1.0, 0.4, 2700.0),
    solid("cast_iron", Metal, 0x5E5F61, 1.0, 0.6, 7200.0).with(Finish::Cast),
    solid("chrome", Metal, 0xE4E6E8, 1.0, 0.05, 7190.0).with(Finish::Plain),
    solid("brass", Metal, 0xD9B467, 1.0, 0.28, 8500.0),
    solid("copper", Metal, 0xE0946A, 1.0, 0.25, 8960.0),
    solid("bronze", Metal, 0xB8874F, 1.0, 0.35, 8800.0),
    solid("gold", Metal, 0xF3C766, 1.0, 0.2, 19300.0).with(Finish::Plain),
    solid("titanium", Metal, 0xA7A39C, 1.0, 0.35, 4500.0).with(Finish::Brushed),
    solid("zinc", Metal, 0x8E949A, 1.0, 0.5, 7140.0),
    solid("aluminum_polished", Metal, 0xE6E8EA, 1.0, 0.08, 2700.0).with(Finish::Plain),
    solid("anodized_aluminum_red", Metal, 0xB0282E, 1.0, 0.38, 2700.0),
    solid("anodized_aluminum_blue", Metal, 0x2A4FA8, 1.0, 0.38, 2700.0),
    solid("anodized_aluminum_gold", Metal, 0xC9A24A, 1.0, 0.38, 2700.0),
    // Plastics.
    solid("abs_white", Plastic, 0xEDEBE6, 0.0, 0.45, 1050.0).with(Finish::Molded),
    solid("abs_black", Plastic, 0x1E1F21, 0.0, 0.45, 1050.0).with(Finish::Molded),
    solid("pla", Plastic, 0xD8D3C8, 0.0, 0.4, 1240.0).with(Finish::Molded),
    solid("nylon", Plastic, 0xE6E1D3, 0.0, 0.55, 1150.0).with(Finish::Molded),
    solid("polypropylene", Plastic, 0xE9E7E1, 0.0, 0.5, 905.0).with(Finish::Molded),
    solid("plastic_glossy_red", Plastic, 0xC2272D, 0.0, 0.15, 1050.0),
    solid("plastic_matte_blue", Plastic, 0x2F5DA8, 0.0, 0.6, 1050.0).with(Finish::Molded),
    solid("plastic_glossy_black", Plastic, 0x101113, 0.0, 0.1, 1050.0).with(Finish::Plain),
    solid("plastic_glossy_white", Plastic, 0xF2F2EF, 0.0, 0.12, 1050.0).with(Finish::Plain),
    // Paint over steel: the colour's own soft highlight under the
    // lacquer's sharp one. The metallic one has flake in its colour coat.
    solid("car_paint_red", Paint, 0xA80F18, 0.0, 0.5, 7850.0)
        .with(Finish::Plain)
        .coated(),
    solid("car_paint_blue", Paint, 0x10357F, 0.0, 0.5, 7850.0)
        .with(Finish::Plain)
        .coated(),
    solid("car_paint_black", Paint, 0x08080A, 0.0, 0.5, 7850.0)
        .with(Finish::Plain)
        .coated(),
    solid("car_paint_white", Paint, 0xECECE8, 0.0, 0.5, 7850.0)
        .with(Finish::Plain)
        .coated(),
    solid("car_paint_silver", Paint, 0xB4B7BB, 0.85, 0.42, 7850.0)
        .with(Finish::Plain)
        .coated(),
    solid("powder_coat_black", Paint, 0x1B1C1E, 0.0, 0.55, 7850.0).with(Finish::Molded),
    solid("powder_coat_white", Paint, 0xE8E8E4, 0.0, 0.5, 7850.0).with(Finish::Molded),
    clear("acrylic_clear", Plastic, 0xFFFFFF, 0.02, 0.95, 1.49, 1180.0),
    clear(
        "polycarbonate_clear",
        Plastic,
        0xF4F7F8,
        0.05,
        0.9,
        1.58,
        1200.0,
    ),
    // Woods.
    solid("oak", Wood, 0xA97C50, 0.0, 0.6, 750.0).with(Finish::Wood),
    solid("walnut", Wood, 0x5D3F2B, 0.0, 0.55, 650.0).with(Finish::Wood),
    solid("maple", Wood, 0xD9B98B, 0.0, 0.5, 700.0).with(Finish::Wood),
    solid("pine", Wood, 0xD6B27A, 0.0, 0.65, 500.0).with(Finish::Wood),
    solid("cherry", Wood, 0x9B5A3C, 0.0, 0.5, 600.0).with(Finish::Wood),
    solid("plywood", Wood, 0xCFAF80, 0.0, 0.7, 600.0).with(Finish::Wood),
    solid("mdf", Wood, 0x9C8366, 0.0, 0.8, 750.0).with(Finish::Cast),
    solid("oak_floor", Wood, 0xB58A5C, 0.0, 0.5, 750.0).with(Finish::Boards),
    solid("walnut_floor", Wood, 0x6B4A33, 0.0, 0.45, 650.0).with(Finish::Boards),
    // Glass.
    clear("glass_clear", Glass, 0xFFFFFF, 0.0, 1.0, 1.52, 2500.0),
    clear("glass_frosted", Glass, 0xF2F5F5, 0.35, 0.9, 1.52, 2500.0).with(Finish::Frosted),
    clear("glass_tinted", Glass, 0x7FA39A, 0.0, 0.95, 1.52, 2500.0),
    // Stone and ceramic.
    solid("concrete", Stone, 0x9E9C97, 0.0, 0.9, 2400.0).with(Finish::Concrete),
    solid("marble_white", Stone, 0xE8E6E1, 0.0, 0.2, 2700.0).with(Finish::Marble),
    solid("granite", Stone, 0x5F5E5C, 0.0, 0.45, 2750.0).with(Finish::Granite),
    solid("ceramic_white", Stone, 0xF1F0EC, 0.0, 0.1, 2400.0).with(Finish::Plain),
    // What buildings are made of and covered with.
    solid("limestone", Stone, 0xCFC6B4, 0.0, 0.8, 2300.0).with(Finish::Concrete),
    solid("brick_red", Stone, 0x9A5440, 0.0, 0.85, 1900.0).with(Finish::Bricks),
    solid("terracotta", Stone, 0xA3614A, 0.0, 0.75, 2000.0).with(Finish::Cast),
    solid("slate", Stone, 0x4A4F56, 0.0, 0.55, 2750.0).with(Finish::Cast),
    solid("plaster_white", Stone, 0xE6E2DA, 0.0, 0.85, 1200.0).with(Finish::Molded),
    // Rubber and soft.
    solid("rubber_black", Rubber, 0x18191A, 0.0, 0.85, 1100.0).with(Finish::Molded),
    solid("silicone", Rubber, 0xDCDCD8, 0.0, 0.6, 1100.0).with(Finish::Molded),
    solid("leather_brown", Rubber, 0x6B4630, 0.0, 0.7, 860.0).with(Finish::Leather),
];

/// The entry with this id.
pub fn find(id: &str) -> Option<&'static PhysicalMaterial> {
    LIBRARY.iter().find(|m| m.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_every_shelf_has_something() {
        let mut ids: Vec<&str> = LIBRARY.iter().map(|m| m.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "an id twice");
        for c in Category::ALL {
            assert!(LIBRARY.iter().any(|m| m.category == c), "{c:?} is empty");
        }
        for m in LIBRARY {
            assert!(
                m.density > 0.0 && (0.0..=1.0).contains(&m.roughness),
                "{}",
                m.id
            );
        }
    }

    #[test]
    fn a_physical_material_paints_and_weighs() {
        let oak = find("oak").unwrap().material("Oak");
        assert_eq!(oak.density, Some(750.0));
        assert_eq!(oak.physical.as_deref(), Some("oak"));
        assert_eq!(oak.metallic, 0.0);
        let glass = find("glass_clear").unwrap().material("Glass");
        assert!(glass.transmission > 0.9);
        // Clear glass is plain; oak has its grain as a graph.
        assert!(glass.graph.is_none());
        assert!(oak.graph.is_some());
    }

    /// Read at the UVs, a finish is the same stuff: known for what it is, its
    /// grain made again in another colour, still at the UVs.
    #[test]
    fn a_finish_along_the_uvs_is_still_the_librarys() {
        for m in LIBRARY {
            let mut material = m.along_uv(m.id);
            assert!(is_as_made(&material), "{}", m.id);
            if m.finish == Finish::Plain {
                assert!(material.graph.is_none());
                continue;
            }
            let reads = |m: &Material| {
                let graph = m.graph.as_ref().unwrap();
                let uv = |n: usize| matches!(graph.nodes[n].kind, NodeKind::TexCoord);
                graph
                    .links
                    .iter()
                    .filter(|l| uv(l.from_node))
                    .map(|l| l.from_socket)
                    .collect::<Vec<_>>()
            };
            let was = reads(&material);
            assert!(!was.is_empty() && was.iter().all(|s| *s == 1), "{}", m.id);
            change(&mut material, |m| {
                m.base_color = SceneRgb::new(0.0, 0.3, 0.1)
            });
            assert!(has_own_finish(&material) && !is_as_made(&material));
            assert_eq!(reads(&material), was, "{}", m.id);
        }
    }

    #[test]
    fn every_finish_is_a_graph_that_drives_the_surface() {
        for m in LIBRARY {
            let material = m.material(m.id);
            let Some(graph) = &material.graph else {
                assert_eq!(m.finish, Finish::Plain, "{}", m.id);
                continue;
            };
            // Something reaches the surface — a colour, a roughness or a
            // normal — or the finish draws as nothing.
            assert!(
                [BASE, ROUGHNESS, NORMAL]
                    .iter()
                    .any(|socket| graph.incoming(0, *socket).is_some()),
                "{}",
                m.id
            );
            // And the numbers the plain material has, it keeps.
            let NodeKind::Surface { transmission, .. } = graph.nodes[0].kind else {
                panic!("the surface first");
            };
            assert_eq!(transmission, m.transmission, "{}", m.id);
        }
    }
}
