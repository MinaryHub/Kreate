//! Drawing sheets kept in the document: the paper, the views laid on it, and
//! what is written about the parts there. See design/2d-drafting.md §9.
//!
//! What is kept is what somebody decided — which views, where they go, a
//! tolerance, a note — and not the lines, which are drawn afresh from the
//! parts every time (`kreate_io::sheet`). So a sheet follows its model, and
//! what was put on it stays.
//!
//! Lengths on the paper are millimetres of paper from its lower left corner,
//! up and to the right. Lengths on the parts are metres, in the world.

use kreate_math::{DVec2, DVec3};
use kreate_reflect::Uid;

use crate::drawing::Tolerance;

/// A sheet of the ISO A series.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Paper {
    A4,
    #[default]
    A3,
    A2,
    A1,
    A0,
}

impl Paper {
    pub const ALL: [Paper; 5] = [Paper::A4, Paper::A3, Paper::A2, Paper::A1, Paper::A0];

    pub fn name(self) -> &'static str {
        match self {
            Paper::A4 => "A4",
            Paper::A3 => "A3",
            Paper::A2 => "A2",
            Paper::A1 => "A1",
            Paper::A0 => "A0",
        }
    }

    pub fn from_name(name: &str) -> Option<Paper> {
        Paper::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(name.trim()))
    }

    /// Width and height upright, in millimetres.
    pub fn size_mm(self) -> (f64, f64) {
        match self {
            Paper::A4 => (210.0, 297.0),
            Paper::A3 => (297.0, 420.0),
            Paper::A2 => (420.0, 594.0),
            Paper::A1 => (594.0, 841.0),
            Paper::A0 => (841.0, 1189.0),
        }
    }
}

/// Where the views go about the front: ISO 128-30.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Projection {
    /// The top view below the front, the view from the right on its left.
    First,
    /// The top view above the front, the view from the right on its right:
    /// KS B 0001's.
    #[default]
    Third,
}

/// The scales to choose from, largest first: ISO 5455's, and between them
/// those that buildings are drawn at.
pub const SCALES: [f64; 20] = [
    50.0,
    20.0,
    10.0,
    5.0,
    2.0,
    1.0,
    1.0 / 2.0,
    1.0 / 5.0,
    1.0 / 10.0,
    1.0 / 20.0,
    1.0 / 30.0,
    1.0 / 50.0,
    1.0 / 60.0,
    1.0 / 100.0,
    1.0 / 200.0,
    1.0 / 300.0,
    1.0 / 500.0,
    1.0 / 600.0,
    1.0 / 1000.0,
    1.0 / 2000.0,
];

/// Whether a scale is one of ISO 5455's, which are what is chosen from when
/// nobody chooses.
fn is_iso(scale: f64) -> bool {
    let n = if scale < 1.0 { 1.0 / scale } else { scale };
    let lead = n / 10f64.powf(n.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .iter()
        .any(|v| (lead - v).abs() < 1e-6)
}

/// The largest ISO scale not above `fit`; the smallest there is when none is.
pub fn standard_scale(fit: f64) -> f64 {
    SCALES
        .iter()
        .copied()
        .filter(|s| is_iso(*s))
        .find(|s| *s <= fit * (1.0 + 1e-9))
        .unwrap_or(SCALES[SCALES.len() - 1])
}

/// A scale as a drawing writes it: `1:2`, `5:1`, `1:1`.
pub fn scale_label(scale: f64) -> String {
    let trim = |v: f64| {
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    if scale >= 1.0 {
        format!("{}:1", trim(scale))
    } else {
        format!("1:{}", trim(1.0 / scale))
    }
}

/// A scale from the way a drawing writes it: `1:50`, `2:1`, `0.5`.
pub fn scale_from(text: &str) -> Option<f64> {
    let text = text.trim();
    let scale = match text.split_once([':', '/']) {
        Some((a, b)) => a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?,
        None => text.parse().ok()?,
    };
    (scale.is_finite() && scale > 1e-6 && scale < 1e6).then_some(scale)
}

/// Which way a view looks at the parts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Side {
    /// Along +Y: X across, Z up.
    #[default]
    Front,
    Back,
    Left,
    /// Along −X: Y across, Z up.
    Right,
    /// Down: X across, Y up the page.
    Top,
    Bottom,
    /// From the front, the right and above.
    Iso,
}

impl Side {
    pub const ALL: [Side; 7] = [
        Side::Front,
        Side::Back,
        Side::Left,
        Side::Right,
        Side::Top,
        Side::Bottom,
        Side::Iso,
    ];

    pub fn tag(self) -> &'static str {
        match self {
            Side::Front => "front",
            Side::Back => "back",
            Side::Left => "left",
            Side::Right => "right",
            Side::Top => "top",
            Side::Bottom => "bottom",
            Side::Iso => "iso",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Side> {
        Side::ALL.into_iter().find(|s| s.tag() == tag)
    }

    /// Toward whoever looks, and to the right on the page, in the world.
    pub fn basis(self) -> (DVec3, DVec3) {
        match self {
            Side::Front => (-DVec3::Y, DVec3::X),
            Side::Back => (DVec3::Y, -DVec3::X),
            Side::Left => (-DVec3::X, -DVec3::Y),
            Side::Right => (DVec3::X, DVec3::Y),
            Side::Top => (DVec3::Z, DVec3::X),
            // Turned over about the front's line, as either projection has it.
            Side::Bottom => (-DVec3::Z, DVec3::X),
            Side::Iso => {
                let toward = DVec3::new(1.0, -1.0, 1.0).normalize();
                (toward, DVec3::Z.cross(toward).normalize())
            }
        }
    }

    /// Up on the page, in the world.
    pub fn up(self) -> DVec3 {
        let (toward, right) = self.basis();
        toward.cross(right)
    }

    /// A point of the world on the page, in metres.
    pub fn project(self, p: DVec3) -> DVec2 {
        let (_, right) = self.basis();
        DVec2::new(p.dot(right), p.dot(self.up()))
    }

    /// Which of the world's axes it looks along: 0 for X, 1 for Y, 2 for Z.
    pub fn axis(self) -> Option<usize> {
        match self {
            Side::Left | Side::Right => Some(0),
            Side::Front | Side::Back => Some(1),
            Side::Top | Side::Bottom => Some(2),
            Side::Iso => None,
        }
    }
}

/// A table of what there is of a building, drawn from the parts as they stand
/// like everything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableKind {
    /// Every kind of door, by the mark it has on the plans.
    Doors,
    Windows,
    /// The rooms, storey by storey, with their areas.
    Rooms,
    /// How the walls are built up, and how much there is of each.
    Walls,
    /// How much there is of everything.
    Quantities,
}

impl TableKind {
    pub const ALL: [TableKind; 5] = [
        TableKind::Doors,
        TableKind::Windows,
        TableKind::Rooms,
        TableKind::Walls,
        TableKind::Quantities,
    ];

    pub fn tag(self) -> &'static str {
        match self {
            TableKind::Doors => "doors",
            TableKind::Windows => "windows",
            TableKind::Rooms => "rooms",
            TableKind::Walls => "walls",
            TableKind::Quantities => "quantities",
        }
    }

    pub fn from_tag(tag: &str) -> Option<TableKind> {
        TableKind::ALL.into_iter().find(|k| k.tag() == tag)
    }
}

/// What a view shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// The parts from a side.
    From(Side),
    /// The parts cut square to the way a side looks, and what is beyond the
    /// cut: a section, or a floor's plan when it is from the top.
    Cut {
        side: Side,
        /// Where the cut is along the axis the side looks along, in the
        /// world. With nothing given it is through the middle.
        at: Option<f64>,
        /// Its letter: the A of SECTION A-A. With none, the cut is not
        /// marked on the other views, as a plan's is not.
        letter: String,
    },
    /// A round piece of another view, larger.
    Detail {
        of: u32,
        /// Where its middle is and how far it goes, as shares of the other
        /// view's box: of its width and height, and of the smaller of them.
        centre: DVec2,
        radius: f64,
        letter: String,
    },
    /// A table, and no picture.
    Table(TableKind),
}

impl Look {
    /// How small and how large a detail's `radius` may be: past the smaller
    /// side of a long, thin view too, to take in all of its height.
    pub const DETAIL_RADIUS: (f64, f64) = (0.02, 5.0);

    /// The side it is seen from; a detail's is the other view's.
    pub fn side(&self) -> Option<Side> {
        match self {
            Look::From(side) | Look::Cut { side, .. } => Some(*side),
            Look::Detail { .. } | Look::Table(_) => None,
        }
    }

    pub fn table(&self) -> Option<TableKind> {
        match self {
            Look::Table(kind) => Some(*kind),
            _ => None,
        }
    }
}

/// A view on a sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetView {
    /// Its identity in the sheet; never used again.
    pub id: u32,
    pub look: Look,
    /// Where its middle is on the paper; with none, where the projection has
    /// it go.
    pub at: Option<DVec2>,
    /// Paper length over model length; with none, the sheet's.
    pub scale: Option<f64>,
    /// With the lines that something in front hides, dashed.
    pub hidden: bool,
    /// With the sizes that can be told from the parts: how large they are,
    /// their holes and where those are.
    pub sizes: bool,
    /// What is written under it, in place of what would be.
    pub caption: String,
}

impl SheetView {
    pub fn new(id: u32, look: Look) -> SheetView {
        let iso = matches!(look, Look::From(Side::Iso));
        let whole = matches!(look, Look::From(_));
        let table = look.table().is_some();
        SheetView {
            id,
            look,
            at: None,
            scale: None,
            hidden: whole && !iso,
            sizes: !iso && !table,
            caption: String::new(),
        }
    }
}

/// What there is on a part where something is tied to it, to look for it
/// again when the part has changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hold {
    /// Nothing but the place: somewhere on a surface or along an edge.
    #[default]
    Place,
    Corner,
    /// Half way along an edge.
    Middle,
    /// The middle of a circle.
    Centre,
    /// On a circle.
    Rim,
}

impl Hold {
    pub const ALL: [Hold; 5] = [
        Hold::Place,
        Hold::Corner,
        Hold::Middle,
        Hold::Centre,
        Hold::Rim,
    ];

    pub fn tag(self) -> &'static str {
        match self {
            Hold::Place => "place",
            Hold::Corner => "corner",
            Hold::Middle => "middle",
            Hold::Centre => "centre",
            Hold::Rim => "rim",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Hold> {
        Hold::ALL.into_iter().find(|k| k.tag() == tag)
    }
}

/// A point of a part that something on a sheet is tied to.
///
/// The part is named, and so is where on it the point was: in its own space,
/// and as a share of its box. A part that has moved is followed by the one,
/// a part that has grown by the other.
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    /// In the world, when it was put there; and still, when its part is gone.
    pub at: DVec3,
    pub of: Option<Uid>,
    pub local: DVec3,
    pub share: DVec3,
    pub hold: Hold,
}

impl Anchor {
    /// Tied to nothing but the place.
    pub fn free(at: DVec3) -> Anchor {
        Anchor {
            at,
            of: None,
            local: at,
            share: DVec3::ZERO,
            hold: Hold::Place,
        }
    }
}

/// What a size on a sheet measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeKind {
    /// Between two points, across the page.
    Horizontal,
    /// Between two points, up the page.
    Vertical,
    /// Straight between two points.
    Aligned,
    /// Across a circle: its middle, and a point of it.
    Diameter,
    Radius,
    /// At the first point, between the ways to the other two; or, with four,
    /// between the line of the first two and that of the others.
    Angle,
}

impl SizeKind {
    pub const ALL: [SizeKind; 6] = [
        SizeKind::Horizontal,
        SizeKind::Vertical,
        SizeKind::Aligned,
        SizeKind::Diameter,
        SizeKind::Radius,
        SizeKind::Angle,
    ];

    pub fn tag(self) -> &'static str {
        match self {
            SizeKind::Horizontal => "horizontal",
            SizeKind::Vertical => "vertical",
            SizeKind::Aligned => "aligned",
            SizeKind::Diameter => "diameter",
            SizeKind::Radius => "radius",
            SizeKind::Angle => "angle",
        }
    }

    pub fn from_tag(tag: &str) -> Option<SizeKind> {
        SizeKind::ALL.into_iter().find(|k| k.tag() == tag)
    }

    /// How many points it takes at the least.
    pub fn points(self) -> usize {
        match self {
            SizeKind::Angle => 3,
            _ => 2,
        }
    }
}

/// How a surface is to be made: ISO 21920's symbol.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Finishing {
    /// By any means.
    #[default]
    Any,
    /// By taking material off.
    Machined,
    /// As it comes, with nothing taken off.
    Unmachined,
}

impl Finishing {
    pub const ALL: [Finishing; 3] = [Finishing::Any, Finishing::Machined, Finishing::Unmachined];

    pub fn tag(self) -> &'static str {
        match self {
            Finishing::Any => "any",
            Finishing::Machined => "machined",
            Finishing::Unmachined => "unmachined",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Finishing> {
        Finishing::ALL.into_iter().find(|k| k.tag() == tag)
    }
}

/// What a geometrical tolerance holds: ISO 1101's characteristics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Characteristic {
    Straightness,
    Flatness,
    Roundness,
    Cylindricity,
    LineProfile,
    SurfaceProfile,
    Parallelism,
    Perpendicularity,
    Angularity,
    Position,
    Concentricity,
    Symmetry,
    Runout,
    TotalRunout,
}

impl Characteristic {
    pub const ALL: [Characteristic; 14] = [
        Characteristic::Straightness,
        Characteristic::Flatness,
        Characteristic::Roundness,
        Characteristic::Cylindricity,
        Characteristic::LineProfile,
        Characteristic::SurfaceProfile,
        Characteristic::Parallelism,
        Characteristic::Perpendicularity,
        Characteristic::Angularity,
        Characteristic::Position,
        Characteristic::Concentricity,
        Characteristic::Symmetry,
        Characteristic::Runout,
        Characteristic::TotalRunout,
    ];

    pub fn tag(self) -> &'static str {
        match self {
            Characteristic::Straightness => "straightness",
            Characteristic::Flatness => "flatness",
            Characteristic::Roundness => "roundness",
            Characteristic::Cylindricity => "cylindricity",
            Characteristic::LineProfile => "line_profile",
            Characteristic::SurfaceProfile => "surface_profile",
            Characteristic::Parallelism => "parallelism",
            Characteristic::Perpendicularity => "perpendicularity",
            Characteristic::Angularity => "angularity",
            Characteristic::Position => "position",
            Characteristic::Concentricity => "concentricity",
            Characteristic::Symmetry => "symmetry",
            Characteristic::Runout => "runout",
            Characteristic::TotalRunout => "total_runout",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Characteristic> {
        Characteristic::ALL.into_iter().find(|k| k.tag() == tag)
    }

    /// Whether it is held about others, which are named after it.
    pub fn takes_datums(self) -> bool {
        !matches!(
            self,
            Characteristic::Straightness
                | Characteristic::Flatness
                | Characteristic::Roundness
                | Characteristic::Cylindricity
        )
    }
}

/// The material condition a geometrical tolerance is given at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Condition {
    #[default]
    None,
    /// Ⓜ, with the most material.
    Most,
    /// Ⓛ, with the least.
    Least,
}

/// What is written on a sheet, beyond what the parts tell of themselves.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A size between points of the parts.
    Size {
        kind: SizeKind,
        points: Vec<Anchor>,
        /// How far its line, or its number, is from what it measures, in
        /// millimetres of paper: across the line for a length, both ways for
        /// the others.
        offset: DVec2,
        /// In place of the number; `<>` in it stands for the number.
        text: String,
        tolerance: Option<Tolerance>,
    },
    /// Words, with a line to what they are about.
    Note { text: String, to: Option<Anchor> },
    /// How smooth a surface is to be: Ra in micrometres.
    Finish { ra: f64, how: Finishing, to: Anchor },
    /// A geometrical tolerance in its frame. The tolerance is in metres.
    Frame {
        what: Characteristic,
        tolerance: f64,
        /// A round zone, written Ø.
        round: bool,
        condition: Condition,
        datums: Vec<String>,
        to: Option<Anchor>,
    },
    /// The letter a surface is called by in the frames.
    Datum { letter: String, to: Anchor },
}

/// One thing written on a sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetItem {
    /// Its identity in the sheet, from the same count as the views'.
    pub id: u32,
    /// The view it is written on; 0 for the paper itself.
    pub view: u32,
    /// Where it is written, but for a size, which says so itself: from the
    /// point it is about in millimetres of paper, or on the paper when it is
    /// about none.
    pub at: DVec2,
    pub item: Item,
}

/// What a sheet's title block says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TitleBlock {
    pub title: String,
    pub number: String,
    pub revision: String,
    pub material: String,
    pub author: String,
    pub date: String,
    /// What holds where nothing else is said: `ISO 2768-mK`.
    pub general: String,
}

/// A drawing sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    /// Its identity among the document's sheets; never used again.
    pub id: u32,
    pub name: String,
    pub paper: Paper,
    pub landscape: bool,
    pub projection: Projection,
    /// Paper length over model length; with none, the largest standard scale
    /// the views fit at.
    pub scale: Option<f64>,
    pub block: TitleBlock,
    /// The objects drawn; with none named, all that are shown.
    pub objects: Vec<Uid>,
    /// With a parts list, and the parts numbered.
    pub list: bool,
    pub views: Vec<SheetView>,
    pub items: Vec<SheetItem>,
    /// The next identity to give a view or an item.
    pub next: u32,
}

impl Default for Sheet {
    fn default() -> Self {
        Sheet::with(&[
            Look::From(Side::Front),
            Look::From(Side::Top),
            Look::From(Side::Right),
            Look::From(Side::Iso),
        ])
    }
}

impl Sheet {
    /// A sheet with these views.
    pub fn with(looks: &[Look]) -> Sheet {
        let mut sheet = Sheet {
            id: 0,
            name: String::new(),
            paper: Paper::A3,
            landscape: true,
            projection: Projection::Third,
            scale: None,
            block: TitleBlock::default(),
            objects: Vec::new(),
            list: true,
            views: Vec::new(),
            items: Vec::new(),
            next: 1,
        };
        for look in looks {
            sheet.add_view(look.clone());
        }
        sheet
    }

    pub fn add_view(&mut self, look: Look) -> u32 {
        let id = self.take_id();
        self.views.push(SheetView::new(id, look));
        id
    }

    pub fn add_item(&mut self, view: u32, at: DVec2, item: Item) -> u32 {
        let id = self.take_id();
        self.items.push(SheetItem { id, view, at, item });
        id
    }

    fn take_id(&mut self) -> u32 {
        let used = self.views.iter().map(|v| v.id);
        let used = used.chain(self.items.iter().map(|i| i.id)).max();
        let id = self.next.max(used.unwrap_or(0) + 1);
        self.next = id + 1;
        id
    }

    pub fn view(&self, id: u32) -> Option<&SheetView> {
        self.views.iter().find(|v| v.id == id)
    }

    pub fn view_mut(&mut self, id: u32) -> Option<&mut SheetView> {
        self.views.iter_mut().find(|v| v.id == id)
    }

    pub fn item(&self, id: u32) -> Option<&SheetItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn item_mut(&mut self, id: u32) -> Option<&mut SheetItem> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    /// Takes away a view, with the details of it and what is written on
    /// them, or a single thing written. Whether there was one.
    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.views.len() + self.items.len();
        let mut gone = vec![id];
        // A detail may be of a detail.
        loop {
            let more: Vec<u32> = self
                .views
                .iter()
                .filter(|v| matches!(&v.look, Look::Detail { of, .. } if gone.contains(of)))
                .map(|v| v.id)
                .filter(|v| !gone.contains(v))
                .collect();
            if more.is_empty() {
                break;
            }
            gone.extend(more);
        }
        self.views.retain(|v| !gone.contains(&v.id));
        self.items
            .retain(|i| !gone.contains(&i.id) && !gone.contains(&i.view));
        self.views.len() + self.items.len() < before
    }

    /// The next letter for a section or a detail: A, B, C and so on, without
    /// I and O, which are read for numbers.
    pub fn next_letter(&self) -> String {
        let used: Vec<&str> = self
            .views
            .iter()
            .filter_map(|v| match &v.look {
                Look::Cut { letter, .. } | Look::Detail { letter, .. } => Some(letter.as_str()),
                Look::From(_) | Look::Table(_) => None,
            })
            .collect();
        ('A'..='Z')
            .filter(|c| !matches!(c, 'I' | 'O'))
            .map(String::from)
            .find(|c| !used.contains(&c.as_str()))
            .unwrap_or_else(|| "A".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_is_the_largest_iso_one_that_fits() {
        assert_eq!(standard_scale(1.3), 1.0);
        assert_eq!(standard_scale(0.37), 0.2);
        assert_eq!(standard_scale(7.0), 5.0);
        // 1:30 and 1:60 are there to be chosen, not to be come by.
        assert_eq!(standard_scale(1.0 / 25.0), 1.0 / 50.0);
        assert_eq!(standard_scale(1.0 / 55.0), 1.0 / 100.0);
        assert_eq!(standard_scale(1e-9), 1.0 / 2000.0);
        for (scale, label) in [
            (0.5, "1:2"),
            (5.0, "5:1"),
            (1.0, "1:1"),
            (1.0 / 30.0, "1:30"),
        ] {
            assert_eq!(scale_label(scale), label);
            assert!((scale_from(label).unwrap() - scale).abs() < 1e-12);
        }
        assert_eq!(scale_from("1/50"), Some(0.02));
        assert_eq!(scale_from("none"), None);
        assert_eq!(scale_from("1:0"), None);
    }

    /// Every side's page is seen from where it says, right-handed: up is up
    /// for those about the parts.
    #[test]
    fn a_side_looks_the_way_it_says() {
        let p = DVec3::new(1.0, 2.0, 3.0);
        for (side, want) in [
            (Side::Front, [1.0, 3.0]),
            (Side::Back, [-1.0, 3.0]),
            (Side::Left, [-2.0, 3.0]),
            (Side::Right, [2.0, 3.0]),
            (Side::Top, [1.0, 2.0]),
            (Side::Bottom, [1.0, -2.0]),
        ] {
            assert_eq!(side.project(p), DVec2::from(want), "{side:?}");
            let (toward, right) = side.basis();
            assert!(right.cross(side.up()).distance(toward) < 1e-12);
            assert_eq!(Side::from_tag(side.tag()), Some(side));
        }
        assert!(Side::Iso.up().z > 0.5);
    }

    /// A view goes with the details of it and what is written on them, and
    /// an identity is not given twice.
    #[test]
    fn a_view_goes_with_what_hangs_on_it() {
        let mut s = Sheet::default();
        let front = s.views[0].id;
        let detail = s.add_view(Look::Detail {
            of: front,
            centre: DVec2::splat(0.5),
            radius: 0.2,
            letter: s.next_letter(),
        });
        let finer = s.add_view(Look::Detail {
            of: detail,
            centre: DVec2::splat(0.5),
            radius: 0.2,
            letter: s.next_letter(),
        });
        assert_eq!(s.next_letter(), "C");
        let note = |text: &str| Item::Note {
            text: text.into(),
            to: None,
        };
        let on_detail = s.add_item(finer, DVec2::ZERO, note("fine"));
        let on_paper = s.add_item(0, DVec2::ZERO, note("all over"));
        assert!(s.remove(front));
        assert_eq!(s.views.len(), 3);
        assert!(s.item(on_detail).is_none() && s.item(on_paper).is_some());
        assert!(!s.remove(front), "gone already");
        let id = s.add_view(Look::From(Side::Back));
        assert!(id > on_paper);
    }
}
